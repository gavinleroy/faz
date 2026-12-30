use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, KeyboardEnhancementFlags, MouseEvent, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::supports_keyboard_enhancement;
use ratatui::crossterm::ExecutableCommand;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::DefaultTerminal;
use ratatui_textarea::{Input, TextArea, WrapMode};
use ratatui_themes::{Theme, ThemeName};

use crate::core::context::{self, ContextRow};
use crate::core::engine::Engine;
use crate::core::group::{self, group_entries, ListEntry};
use crate::core::manifest::Manifest;
use crate::core::review;
use crate::tui::prefs;

const TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Window {
    Discussions,
    Building,
}

/// Read-only view of the code around a discussion; the discussions
/// themselves are collapsed to markers (they live in the thread panel).
pub struct ContextView {
    pub title: String,
    pub rows: Vec<ContextRow>,
    /// usize::MAX = center on the active marker at first render.
    pub scroll: usize,
    pub active_row: usize,
    /// Stashed at render time for page-sized scrolling.
    pub view_height: u16,
}

pub struct App {
    /// The headless engine: review state, watcher supervision, auto-rescan.
    pub engine: Engine,
    pub window: Window,
    pub theme: Theme,
    /// Selection into `disc_entries()` (problems + threads, grouped).
    pub disc_sel: usize,
    /// Some(editor) while composing a reply in the Discussions window.
    /// A real text editor: cursor movement, soft word-wrap, multi-line
    /// (plain Enter inserts a newline; only modified Enter sends).
    pub compose: Option<TextArea<'static>>,
    /// Lines the chat view is scrolled up from the bottom.
    pub chat_scroll: usize,
    /// Chat viewport height, stashed at render time for page-sized scrolling.
    pub chat_view_height: u16,
    /// Terminal reports modified Enter (kitty keyboard protocol).
    pub enhanced_keys: bool,
    /// Some((selection, theme-to-revert-to)) while the theme picker is open.
    /// Selection is live-previewed; Esc restores the original.
    pub theme_picker: Option<(usize, ThemeName)>,
    /// Some while the read-only code-context overlay is open (`x`).
    pub context_view: Option<ContextView>,
    /// The inline context panel (wide Discussions layouts): cached so the
    /// file isn't re-read every frame, rebuilt when the selection or the
    /// review state changes.
    pub side_context: Option<ContextView>,
    side_context_key: Option<(PathBuf, usize)>,
    /// Where the inline context panel was last drawn — routes wheel events.
    pub side_ctx_rect: Option<Rect>,
    /// Thread index awaiting complete-confirmation (`c` pressed once).
    pending_complete: Option<usize>,
    pub notice: Option<String>,
    should_quit: bool,
}

impl App {
    pub fn new(manifest: Option<Manifest>, root: PathBuf, theme: Theme) -> anyhow::Result<Self> {
        Ok(Self {
            engine: Engine::new(manifest, root)?,
            window: Window::Discussions,
            theme,
            disc_sel: 0,
            compose: None,
            chat_scroll: 0,
            chat_view_height: 0,
            enhanced_keys: false,
            theme_picker: None,
            context_view: None,
            side_context: None,
            side_context_key: None,
            side_ctx_rect: None,
            pending_complete: None,
            notice: None,
            should_quit: false,
        })
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> anyhow::Result<()> {
        self.enhanced_keys = push_enhanced_keys();
        // Without capture, terminals translate the wheel into arrow keys in
        // the alternate screen — trackpad scrolling changed the selection.
        let _ = std::io::stdout().execute(EnableMouseCapture);
        let size = terminal.size()?;
        let (rows, cols) = pty_size(size.height, size.width);
        self.engine.start_watcher(rows, cols)?;

        while !self.should_quit {
            let ticked = self.engine.tick();
            if let Some(err) = ticked.error {
                self.notice = Some(err);
            }
            if ticked.review {
                // Entries may have moved; a pending confirmation must not
                // fire on a different thread than the one it was armed for.
                self.pending_complete = None;
                self.invalidate_side_context();
                let len = self.disc_entries().len();
                self.disc_sel = self.disc_sel.min(len.saturating_sub(1));
            }
            terminal.draw(|frame| crate::tui::ui::render(frame, &mut self))?;

            if event::poll(TICK)? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        self.on_key(key, terminal);
                    }
                    Event::Mouse(mouse) => self.on_mouse(mouse),
                    Event::Resize(cols, rows) => {
                        let (r, c) = pty_size(rows, cols);
                        self.engine.resize_pty(r, c);
                    }
                    _ => {}
                }
            }
        }

        let _ = std::io::stdout().execute(DisableMouseCapture);
        pop_enhanced_keys(self.enhanced_keys);
        // WatcherHandle::Drop reaps the watcher process group on every exit
        // path, including `?` errors above.
        Ok(())
    }

    pub fn disc_entries(&self) -> Vec<(String, ListEntry)> {
        group_entries(&self.engine.review)
    }

    /// The thread index behind the current selection, if it is a thread.
    pub fn selected_thread(&self) -> Option<usize> {
        match self.disc_entries().get(self.disc_sel)? {
            (_, ListEntry::Thread(i)) => Some(*i),
            _ => None,
        }
    }

    /// Threads needing you + problems: the header badge count.
    pub fn attention_count(&self) -> usize {
        group::attention_count(&self.engine.review)
    }

    /// Wheel scrolling: the thread in Discussions (the reply editor is its
    /// own layout region below the messages, so it stays pinned), the list
    /// in the theme picker.
    fn on_mouse(&mut self, mouse: MouseEvent) {
        let up = match mouse.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            _ => return,
        };
        if self.theme_picker.is_some() {
            self.picker_move(if up { -1 } else { 1 });
            return;
        }
        if let Some(cv) = &mut self.context_view {
            cv.scroll = if up {
                cv.scroll.saturating_sub(3)
            } else {
                cv.scroll.saturating_add(3)
            };
            return;
        }
        // Wheel over the inline context panel scrolls it, not the chat.
        if let (Some(rect), Some(cv)) = (self.side_ctx_rect, self.side_context.as_mut()) {
            if rect.contains(Position::new(mouse.column, mouse.row)) {
                cv.scroll = if up {
                    cv.scroll.saturating_sub(3)
                } else {
                    cv.scroll.saturating_add(3)
                };
                return;
            }
        }
        match self.window {
            Window::Discussions => self.scroll_chat_lines(if up { 3 } else { -3 }),
            Window::Building => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, terminal: &mut DefaultTerminal) {
        self.notice = None;
        // Any key other than the confirming `c` cancels a pending complete.
        let pending = self.pending_complete.take();

        // Context overlay: read-only, scroll and close only.
        if let Some(cv) = &mut self.context_view {
            let page = cv.view_height.saturating_sub(1).max(1) as usize;
            match key.code {
                KeyCode::Esc | KeyCode::Char('x') => self.context_view = None,
                KeyCode::Up => cv.scroll = cv.scroll.saturating_sub(1),
                KeyCode::Down => cv.scroll = cv.scroll.saturating_add(1),
                KeyCode::PageUp => cv.scroll = cv.scroll.saturating_sub(page),
                KeyCode::PageDown => cv.scroll = cv.scroll.saturating_add(page),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                _ => {}
            }
            return;
        }

        // Theme picker captures navigation while open.
        if let Some((_, original)) = self.theme_picker {
            match key.code {
                KeyCode::Up => self.picker_move(-1),
                KeyCode::Down => self.picker_move(1),
                KeyCode::Enter => {
                    self.theme_picker = None;
                    match prefs::save_theme(self.theme.name) {
                        Ok(()) => {
                            self.notice =
                                Some(format!("theme: {} (saved)", self.theme.name.display_name()));
                        }
                        Err(err) => self.notice = Some(format!("theme not saved: {err}")),
                    }
                }
                KeyCode::Esc | KeyCode::Char('t') => {
                    self.theme = Theme::new(original);
                    self.theme_picker = None;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                _ => {}
            }
            return;
        }

        // Compose mode captures everything (so 'q' types a q, not quit).
        if let Some(editor) = &mut self.compose {
            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => self.close_compose(),
                // Plain Enter is too easy to fat-finger; only a modified
                // Enter sends (plain Enter is a newline in the editor).
                // Shift/Cmd need the kitty keyboard protocol; Alt+Enter
                // (ESC CR) works in effectively every terminal.
                KeyCode::Enter
                    if key.modifiers.intersects(
                        KeyModifiers::SHIFT | KeyModifiers::SUPER | KeyModifiers::ALT,
                    ) =>
                {
                    self.send_reply();
                }
                // PgUp/PgDn stay with the chat so the thread can be reread
                // mid-draft; everything else goes to the editor.
                KeyCode::PageUp => self.scroll_chat(1),
                KeyCode::PageDown => self.scroll_chat(-1),
                _ => {
                    editor.input(Input::from(key));
                }
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true;
            }
            KeyCode::Left => self.cycle_window(-1),
            KeyCode::Right => self.cycle_window(1),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp if self.window == Window::Discussions => self.scroll_chat(1),
            KeyCode::PageDown if self.window == Window::Discussions => self.scroll_chat(-1),
            KeyCode::Char('R') => {
                self.notice = Some("rescanned".to_string());
                self.rescan();
            }
            KeyCode::Char('t') => {
                let all = ThemeName::all();
                let current = all.iter().position(|n| *n == self.theme.name).unwrap_or(0);
                self.theme_picker = Some((current, self.theme.name));
            }
            KeyCode::Char('r') if self.window == Window::Discussions => {
                // Only threads take replies; invalid CRs get fixed in the editor.
                if self.engine.review.me.is_empty() {
                    self.notice =
                        Some("no identity — set FAZ_USER or `git config github.user`".to_string());
                } else if self.selected_thread().is_some() {
                    self.compose = Some(self.new_editor());
                    // The list must not shift under the draft.
                    self.engine.set_hold_rescan(true);
                }
            }
            KeyCode::Char('c') if self.window == Window::Discussions => {
                if pending == Some(self.disc_sel) {
                    self.execute_complete();
                } else {
                    self.request_complete();
                }
            }
            KeyCode::Char('a') if self.window == Window::Discussions => self.toggle_status(),
            KeyCode::Char('x') if self.window == Window::Discussions => self.open_context(),
            KeyCode::Char('e') | KeyCode::Enter => {
                if let Some((file, line)) = self.jump_target() {
                    self.open_editor(terminal, &file, line);
                }
            }
            _ => {}
        }
    }

    /// First `c`: permission check, then arm the confirmation. Only the
    /// thread's reporter or its recipient may complete a CR.
    fn request_complete(&mut self) {
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.engine.review.threads.get(i))
        else {
            return;
        };
        let me = self.engine.review.me.as_str();
        if !thread.can_complete(me) {
            self.notice = Some(thread.complete_refusal());
            return;
        }
        self.pending_complete = Some(self.disc_sel);
        self.notice = Some(
            "press c again to complete — deletes the CR and its discussion from the source"
                .to_string(),
        );
    }

    /// Second `c`: delete the thread's lines from the source file.
    fn execute_complete(&mut self) {
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.engine.review.threads.get(i).cloned())
        else {
            return;
        };
        match review::complete_thread(&self.engine.root, &thread) {
            Ok(()) => {
                self.notice = Some(format!(
                    "completed — removed from {}",
                    thread.file.display()
                ));
                self.rescan_file(&thread.file);
            }
            Err(err) => self.notice = Some(format!("complete failed: {err}")),
        }
    }

    /// `a`: CR -> XCR once it's addressed (the reporter's move), and back.
    fn toggle_status(&mut self) {
        if self.engine.review.me.is_empty() {
            self.notice =
                Some("no identity — set FAZ_USER or `git config github.user`".to_string());
            return;
        }
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.engine.review.threads.get(i).cloned())
        else {
            return;
        };
        match review::toggle_status(&self.engine.root, &thread) {
            Ok(status) => {
                self.notice = Some(match status {
                    review::Status::Xcr => {
                        format!("addressed — back to {} as an XCR", thread.reporter)
                    }
                    review::Status::Cr => "reopened as a CR".to_string(),
                });
                self.rescan_file(&thread.file);
                self.select(&thread.file, thread.line);
            }
            Err(err) => self.notice = Some(format!("status change failed: {err}")),
        }
    }

    /// Follow a discussion that an edit moved to another group.
    fn select(&mut self, file: &std::path::Path, line: usize) {
        let threads = &self.engine.review.threads;
        let found = self.disc_entries().iter().position(|(_, e)| match e {
            ListEntry::Thread(i) => threads[*i].file == file && threads[*i].line == line,
            ListEntry::Invalid(_) => false,
        });
        self.disc_sel = found.unwrap_or(self.disc_sel);
    }

    /// A themed editor for drafting replies (markdown is just text here).
    fn new_editor(&self) -> TextArea<'static> {
        let p = self.theme.palette();
        let mut editor = TextArea::default();
        editor.set_wrap_mode(WrapMode::Word);
        editor.set_style(Style::default().bg(p.bg).fg(p.fg));
        editor.set_cursor_line_style(Style::default());
        editor.set_placeholder_text("reply (markdown ok) — ⏎ newline");
        editor.set_placeholder_style(Style::default().fg(p.muted));
        editor
    }

    /// Close the reply editor and release the rescan hold.
    fn close_compose(&mut self) {
        self.compose = None;
        self.engine.set_hold_rescan(false);
    }

    /// Write the drafted reply into the thread's comment.
    fn send_reply(&mut self) {
        let Some(editor) = &self.compose else { return };
        let draft = editor.lines().join("\n");
        if draft.trim().is_empty() {
            self.close_compose();
            return;
        }
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.engine.review.threads.get(i).cloned())
        else {
            self.close_compose();
            return;
        };
        let me = self.engine.review.me.clone();
        match review::append_reply(&self.engine.root, &thread, &me, &draft) {
            Ok(()) => {
                self.close_compose();
                self.notice = Some("reply added".to_string());
                self.rescan_file(&thread.file);
            }
            // Keep the draft so the text isn't lost on a failed write.
            Err(err) => self.notice = Some(format!("reply failed: {err}")),
        }
    }

    fn cycle_window(&mut self, _dir: i32) {
        self.window = match self.window {
            Window::Discussions => Window::Building,
            Window::Building => Window::Discussions,
        };
        self.chat_scroll = 0;
    }

    /// Scroll the chat pane (not the thread list) by a page.
    fn scroll_chat(&mut self, dir: i32) {
        let page = self.chat_view_height.saturating_sub(1).max(1) as i32;
        self.scroll_chat_lines(dir * page);
    }

    /// Positive = towards older messages. Clamped at render time.
    fn scroll_chat_lines(&mut self, delta: i32) {
        self.chat_scroll = if delta > 0 {
            self.chat_scroll.saturating_add(delta as usize)
        } else {
            self.chat_scroll.saturating_sub((-delta) as usize)
        };
    }

    /// Open the read-only code-context overlay for the selected entry:
    /// the file's code with every discussion collapsed to an icon marker.
    /// Works for invalid CRs too — their line becomes the active marker.
    fn open_context(&mut self) {
        let Some((file, line)) = self.jump_target() else {
            return;
        };
        match context::file_context(&self.engine.review, &self.engine.root, &file, line) {
            Ok((rows, active_row)) => {
                self.context_view = Some(ContextView {
                    title: format!(" Context: {} — read-only ", file.display()),
                    rows,
                    scroll: usize::MAX, // centered on first render
                    active_row,
                    view_height: 0,
                });
            }
            Err(err) => self.notice = Some(format!("cannot read {}: {err}", file.display())),
        }
    }

    /// The inline context panel for the current selection (wide Discussions
    /// layouts). Rebuilds only when the target discussion changes; None when
    /// nothing is selected or the file cannot be read.
    pub fn ensure_side_context(&mut self) -> Option<&mut ContextView> {
        let key = self.jump_target()?;
        if self.side_context_key.as_ref() != Some(&key) {
            self.invalidate_side_context();
            let (rows, active_row) =
                context::file_context(&self.engine.review, &self.engine.root, &key.0, key.1)
                    .ok()?;
            self.side_context = Some(ContextView {
                title: format!(" Context: {} ", key.0.display()),
                rows,
                scroll: usize::MAX, // centered on first render
                active_row,
                view_height: 0,
            });
            self.side_context_key = Some(key);
        }
        self.side_context.as_mut()
    }

    /// Drop the cached inline context (the review state changed under it).
    fn invalidate_side_context(&mut self) {
        self.side_context = None;
        self.side_context_key = None;
    }

    /// Move the theme-picker selection, live-previewing the theme.
    fn picker_move(&mut self, dir: i32) {
        let Some((sel, original)) = self.theme_picker else {
            return;
        };
        let all = ThemeName::all();
        let next = (sel as i32 + dir).clamp(0, all.len() as i32 - 1) as usize;
        self.theme = Theme::new(all[next]);
        self.theme_picker = Some((next, original));
    }

    fn move_selection(&mut self, dir: i32) {
        if self.window != Window::Discussions {
            return;
        }
        let len = self.disc_entries().len();
        if len == 0 {
            self.disc_sel = 0;
            return;
        }
        self.disc_sel = (self.disc_sel as i32 + dir).clamp(0, len as i32 - 1) as usize;
        // Selecting a different thread resets the chat to its newest messages.
        self.chat_scroll = 0;
    }

    fn jump_target(&self) -> Option<(PathBuf, usize)> {
        if self.window != Window::Discussions {
            return None;
        }
        match self.disc_entries().get(self.disc_sel)? {
            (_, ListEntry::Thread(i)) => {
                let t = self.engine.review.threads.get(*i)?;
                Some((t.file.clone(), t.line))
            }
            (_, ListEntry::Invalid(i)) => {
                let o = self.engine.review.invalid.get(*i)?;
                Some((o.file.clone(), o.line))
            }
        }
    }

    /// Suspend the TUI, run `$EDITOR +line file`, resume, rescan.
    fn open_editor(&mut self, terminal: &mut DefaultTerminal, file: &std::path::Path, line: usize) {
        let Ok(editor) = std::env::var("EDITOR") else {
            self.notice = Some("$EDITOR is not set".to_string());
            return;
        };
        let _ = std::io::stdout().execute(DisableMouseCapture);
        pop_enhanced_keys(self.enhanced_keys);
        ratatui::restore();
        let quoted = shell_quote(&file.to_string_lossy());
        let status = Command::new("sh")
            .arg("-c")
            .arg(format!("{editor} +{line} {quoted}"))
            .current_dir(&self.engine.root)
            .status();
        *terminal = ratatui::init();
        self.enhanced_keys = push_enhanced_keys();
        let _ = std::io::stdout().execute(EnableMouseCapture);
        match status {
            Ok(_) => self.rescan(), // the file may have changed under us
            Err(err) => self.notice = Some(format!("editor failed: {err}")),
        }
    }

    fn rescan(&mut self) {
        if let Err(err) = self.engine.rescan() {
            self.notice = Some(format!("rescan failed: {err:#}"));
        }
        self.after_rescan();
    }

    /// Per-file variant: cheaper than a full walk when we know exactly which
    /// file changed (post-reply, post-complete).
    fn rescan_file(&mut self, rel: &std::path::Path) {
        if let Err(err) = self.engine.rescan_file(rel) {
            self.notice = Some(format!("rescan failed: {err:#}"));
        }
        self.after_rescan();
    }

    fn after_rescan(&mut self) {
        self.invalidate_side_context();
        let len = self.disc_entries().len();
        self.disc_sel = self.disc_sel.min(len.saturating_sub(1));
        self.chat_scroll = 0;
    }
}

/// Ask the terminal for the kitty keyboard protocol so modified Enter
/// (Shift/Cmd) is distinguishable from plain Enter. Returns whether it took.
fn push_enhanced_keys() -> bool {
    if matches!(supports_keyboard_enhancement(), Ok(true)) {
        std::io::stdout()
            .execute(PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
            ))
            .is_ok()
    } else {
        false
    }
}

fn pop_enhanced_keys(enabled: bool) {
    if enabled {
        let _ = std::io::stdout().execute(PopKeyboardEnhancementFlags);
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// PTY dimensions from terminal dimensions, minus the TUI chrome
/// (header, footer, pane borders).
fn pty_size(rows: u16, cols: u16) -> (u16, u16) {
    (
        rows.saturating_sub(4).max(4),
        cols.saturating_sub(2).max(20),
    )
}
