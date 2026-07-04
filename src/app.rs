use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, KeyboardEnhancementFlags, MouseEvent, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::supports_keyboard_enhancement;
use ratatui::crossterm::ExecutableCommand;
use ratatui::style::Style;
use ratatui::DefaultTerminal;
use ratatui_textarea::{Input, TextArea, WrapMode};
use ratatui_themes::{Theme, ThemeName};

use crate::manifest::Manifest;
use crate::prefs;
use crate::review::{self, ReviewState};
use crate::watcher::{self, WatcherEvent, WatcherHandle};

/// Building-pane scrollback cap. The buffer is the seam future structured
/// error parsers fold over; keep it a first-class store, not UI state.
const RING_CAPACITY: usize = 10_000;

const TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Window {
    Discussions,
    Building,
}

pub enum WatcherStatus {
    NotConfigured,
    Running,
    Exited(Option<u32>),
}

/// One selectable row of the Discussions list, pointing into ReviewState.
#[derive(Clone, Copy)]
pub enum ListEntry {
    Orphan(usize),
    Thread(usize),
}

/// One display row of the read-only code-context overlay.
#[derive(Debug, PartialEq, Eq)]
pub enum ContextRow {
    Code {
        number: usize,
        text: String,
    },
    /// A discussion's comment lines, collapsed to an icon marker.
    Marker {
        active: bool,
        label: String,
    },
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
    pub window: Window,
    pub manifest: Option<Manifest>,
    pub theme: Theme,
    pub root: PathBuf,
    pub lines: VecDeque<String>,
    pub status: WatcherStatus,
    pub review: ReviewState,
    /// Selection into `disc_entries()` (problems + threads, grouped).
    pub disc_sel: usize,
    /// Some(editor) while composing an XCR reply in the Discussions window.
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
    /// Thread index awaiting complete-confirmation (`c` pressed once).
    pending_complete: Option<usize>,
    pub notice: Option<String>,
    watcher: Option<WatcherHandle>,
    /// Terminal emulation of the watcher's PTY output: the Building pane
    /// renders this screen grid, so clears and colors behave like a real
    /// terminal (the ring buffer above stays as the parser seam).
    term: Option<vt100::Parser>,
    /// The watcher should always be running: when it exits, faz respawns it
    /// with exponential backoff (a broken command can't respawn-loop hot).
    pub restart_attempts: u32,
    pub next_restart_at: Option<Instant>,
    watcher_started: Option<Instant>,
    /// Auto-rescan: file-change events feed a debounced dirty set; changed
    /// files are re-parsed and spliced into the review state.
    fs_events: Option<Receiver<notify::Result<notify::Event>>>,
    _fs_watcher: Option<RecommendedWatcher>,
    fs_ignore: Gitignore,
    dirty_files: HashSet<PathBuf>,
    dirty_since: Option<Instant>,
    should_quit: bool,
}

impl App {
    pub fn new(manifest: Option<Manifest>, root: PathBuf, theme: Theme) -> Self {
        let review = review::scan(&root);
        // Best-effort: no auto-rescan on platforms where watching fails.
        let (fs_watcher, fs_events) = match spawn_fs_watcher(&root) {
            Ok((w, rx)) => (Some(w), Some(rx)),
            Err(_) => (None, None),
        };
        let fs_ignore = build_gitignore(&root);
        Self {
            window: Window::Discussions,
            manifest,
            theme,
            root,
            lines: VecDeque::new(),
            status: WatcherStatus::NotConfigured,
            review,
            disc_sel: 0,
            compose: None,
            chat_scroll: 0,
            chat_view_height: 0,
            enhanced_keys: false,
            theme_picker: None,
            context_view: None,
            pending_complete: None,
            notice: None,
            watcher: None,
            term: None,
            restart_attempts: 0,
            next_restart_at: None,
            watcher_started: None,
            fs_events,
            _fs_watcher: fs_watcher,
            fs_ignore,
            dirty_files: HashSet::new(),
            dirty_since: None,
            should_quit: false,
        }
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal) -> anyhow::Result<()> {
        self.enhanced_keys = push_enhanced_keys();
        // Without capture, terminals translate the wheel into arrow keys in
        // the alternate screen — trackpad scrolling changed the selection.
        let _ = std::io::stdout().execute(EnableMouseCapture);
        self.spawn_watcher(terminal)?;

        while !self.should_quit {
            self.drain_watcher();
            self.maybe_restart_watcher(terminal);
            self.drain_fs_events();
            self.maybe_apply_rescan();
            terminal.draw(|frame| crate::ui::render(frame, &mut self))?;

            if event::poll(TICK)? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        self.on_key(key, terminal);
                    }
                    Event::Mouse(mouse) => self.on_mouse(mouse),
                    Event::Resize(cols, rows) => {
                        let (r, c) = pty_size(rows, cols);
                        if let Some(handle) = &self.watcher {
                            handle.resize(r, c);
                        }
                        if let Some(term) = &mut self.term {
                            term.screen_mut().set_size(r, c);
                        }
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

    /// The unified Discussions list: Problems (orphan XCRs) first, then CRs
    /// grouped by *assignee* — your group first, the rest alphabetically.
    /// Threads arrive from the scanner ordered CR > CR-soon > CR-later.
    pub fn disc_entries(&self) -> Vec<(String, ListEntry)> {
        group_entries(&self.review)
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
        let me = self.review.me.as_str();
        self.review.orphans.len()
            + self
                .review
                .threads
                .iter()
                .filter(|t| t.concerns(me))
                .count()
    }

    fn spawn_watcher(&mut self, terminal: &DefaultTerminal) -> anyhow::Result<()> {
        let Some(manifest) = &self.manifest else {
            return Ok(()); // review-only mode
        };
        let size = terminal.size()?;
        let (rows, cols) = pty_size(size.height, size.width);
        let handle = watcher::spawn(&manifest.watcher.exec, &self.root, rows, cols)?;
        self.watcher = Some(handle);
        // Fresh emulator per spawn: the child assumes a blank screen.
        self.term = Some(vt100::Parser::new(rows, cols, 0));
        self.status = WatcherStatus::Running;
        self.watcher_started = Some(Instant::now());
        Ok(())
    }

    pub fn term_screen(&self) -> Option<&vt100::Screen> {
        self.term.as_ref().map(|t| t.screen())
    }

    /// Respawn the watcher once its backoff delay has elapsed.
    fn maybe_restart_watcher(&mut self, terminal: &DefaultTerminal) {
        let Some(at) = self.next_restart_at else {
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.next_restart_at = None;
        self.watcher = None; // group is already dead; Drop returns fast
        if let Err(err) = self.spawn_watcher(terminal) {
            self.notice = Some(format!("watcher restart failed: {err}"));
            self.schedule_restart();
        }
    }

    /// Collect changed paths into the dirty set (debounce starts anew on
    /// every event, so a save-burst settles before we re-parse).
    fn drain_fs_events(&mut self) {
        let Some(rx) = &self.fs_events else { return };
        let mut paths = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let Ok(event) = event {
                paths.extend(event.paths);
            }
        }
        for path in paths {
            let Ok(rel) = path.strip_prefix(&self.root) else {
                continue;
            };
            if rel.as_os_str().is_empty() || is_rescan_denylisted(rel) {
                continue;
            }
            if self
                .fs_ignore
                .matched_path_or_any_parents(rel, path.is_dir())
                .is_ignore()
            {
                continue;
            }
            // The ignore rules themselves changed: rebuild the matcher.
            if rel == Path::new(".gitignore") || rel == Path::new(".fazignore") {
                self.fs_ignore = build_gitignore(&self.root);
            }
            self.dirty_files.insert(rel.to_path_buf());
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Splice re-parsed files into the review state once events settle.
    /// Deferred while composing so the list can't shift under a draft.
    fn maybe_apply_rescan(&mut self) {
        if self.dirty_files.is_empty() || self.compose.is_some() {
            return;
        }
        if self
            .dirty_since
            .is_none_or(|t| t.elapsed() < RESCAN_DEBOUNCE)
        {
            return;
        }
        for rel in std::mem::take(&mut self.dirty_files) {
            review::rescan_file(&mut self.review, &self.root, &rel);
        }
        self.dirty_since = None;
        // Entries may have moved; a pending confirmation must not fire on a
        // different thread than the one it was armed for.
        self.pending_complete = None;
        let len = self.disc_entries().len();
        self.disc_sel = self.disc_sel.min(len.saturating_sub(1));
    }

    fn schedule_restart(&mut self) {
        // A run that survived a while was healthy: start backoff over.
        if self
            .watcher_started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.restart_attempts = 0;
        }
        let delay = restart_delay(self.restart_attempts);
        self.restart_attempts += 1;
        self.next_restart_at = Some(Instant::now() + delay);
    }

    fn drain_watcher(&mut self) {
        let Some(handle) = &self.watcher else { return };
        let mut events = Vec::new();
        while let Ok(ev) = handle.rx.try_recv() {
            events.push(ev);
        }
        for ev in events {
            match ev {
                WatcherEvent::Chunk(bytes) => {
                    if let Some(term) = &mut self.term {
                        term.process(&bytes);
                    }
                }
                WatcherEvent::Line(line) => {
                    if self.lines.len() == RING_CAPACITY {
                        self.lines.pop_front();
                    }
                    self.lines.push_back(line);
                }
                WatcherEvent::Exited(code) => {
                    self.status = WatcherStatus::Exited(code);
                    if self.manifest.is_some() {
                        self.schedule_restart();
                    }
                }
            }
        }
    }

    /// Wheel scrolling: the thread in Discussions (the reply editor is its
    /// own layout region below the messages, so it stays pinned), selection
    /// in To Do, the list in the theme picker.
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
                KeyCode::Esc => self.compose = None,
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
                self.rescan();
                self.notice = Some("rescanned".to_string());
            }
            KeyCode::Char('t') => {
                let all = ThemeName::all();
                let current = all.iter().position(|n| *n == self.theme.name).unwrap_or(0);
                self.theme_picker = Some((current, self.theme.name));
            }
            KeyCode::Char('r') if self.window == Window::Discussions => {
                // Only threads take replies; orphans get fixed in the editor.
                if self.review.me.is_empty() {
                    self.notice =
                        Some("no identity — set FAZ_USER or `git config github.user`".to_string());
                } else if self.selected_thread().is_some() {
                    self.compose = Some(self.new_editor());
                }
            }
            KeyCode::Char('c') if self.window == Window::Discussions => {
                if pending == Some(self.disc_sel) {
                    self.execute_complete();
                } else {
                    self.request_complete();
                }
            }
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
    /// thread's owner or its assignee may complete a CR.
    fn request_complete(&mut self) {
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.review.threads.get(i))
        else {
            return;
        };
        let me = self.review.me.as_str();
        let allowed = thread.assignee == me || thread.author == me;
        if !allowed {
            let owner = thread.author.clone();
            self.notice = Some(format!(
                "only {} or {} can complete this CR",
                owner, thread.assignee
            ));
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
            .and_then(|i| self.review.threads.get(i).cloned())
        else {
            return;
        };
        match review::complete_thread(&self.root, &thread) {
            Ok(()) => {
                self.rescan();
                self.notice = Some(format!(
                    "completed — removed from {}",
                    thread.file.display()
                ));
            }
            Err(err) => self.notice = Some(format!("complete failed: {err}")),
        }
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

    /// Write the drafted XCR into the source file under the thread.
    fn send_reply(&mut self) {
        let Some(editor) = &self.compose else { return };
        let draft = editor.lines().join("\n");
        if draft.trim().is_empty() {
            self.compose = None;
            return;
        }
        let Some(thread) = self
            .selected_thread()
            .and_then(|i| self.review.threads.get(i).cloned())
        else {
            self.compose = None;
            return;
        };
        let me = self.review.me.clone();
        match review::append_reply(&self.root, &thread, &me, &draft) {
            Ok(()) => {
                self.compose = None;
                self.rescan();
                self.notice = Some("reply added".to_string());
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
    /// Works for orphans too — their line becomes the active marker.
    fn open_context(&mut self) {
        let Some(entry) = self.disc_entries().get(self.disc_sel).map(|(_, e)| *e) else {
            return;
        };
        let file = match entry {
            ListEntry::Thread(i) => self.review.threads[i].file.clone(),
            ListEntry::Orphan(i) => self.review.orphans[i].file.clone(),
        };
        let path = self.root.join(&file);
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) => {
                self.notice = Some(format!("cannot read {}: {err}", file.display()));
                return;
            }
        };
        let lines: Vec<String> = content.lines().map(str::to_string).collect();
        let mut ranges: Vec<(usize, usize, bool, String)> = self
            .review
            .threads
            .iter()
            .enumerate()
            .filter(|(_, t)| t.file == file)
            .map(|(i, t)| {
                (
                    t.line,
                    t.last_line,
                    matches!(entry, ListEntry::Thread(sel) if sel == i),
                    format!("{} {}", t.kind.label(), t.assignee),
                )
            })
            .collect();
        if let ListEntry::Orphan(i) = entry {
            let o = &self.review.orphans[i];
            ranges.push((o.line, o.line, true, format!("✗ XCR {} (orphan)", o.user)));
        }
        ranges.sort_by_key(|r| r.0);
        let (rows, active_row) = build_context_rows(&lines, &ranges);
        self.context_view = Some(ContextView {
            title: format!(" Context: {} — read-only ", file.display()),
            rows,
            scroll: usize::MAX, // centered on first render
            active_row,
            view_height: 0,
        });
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
                let t = self.review.threads.get(*i)?;
                Some((t.file.clone(), t.line))
            }
            (_, ListEntry::Orphan(i)) => {
                let o = self.review.orphans.get(*i)?;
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
            .current_dir(&self.root)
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
        self.review = review::scan(&self.root);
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

/// Grouping for the Discussions list; pure for testability.
pub fn group_entries(review: &ReviewState) -> Vec<(String, ListEntry)> {
    let me = review.me.as_str();
    let mut entries = Vec::new();
    for (i, _) in review.orphans.iter().enumerate() {
        entries.push(("Problems".to_string(), ListEntry::Orphan(i)));
    }
    let mut assignees: Vec<&str> = review.threads.iter().map(|t| t.assignee.as_str()).collect();
    assignees.sort_unstable();
    assignees.dedup();
    let yours = assignees.iter().copied().filter(|a| *a == me && !me.is_empty());
    let others = assignees.iter().copied().filter(|a| *a != me);
    for user in yours.chain(others) {
        let label = if user == me { format!("{user} (you)") } else { user.to_string() };
        for (i, t) in review.threads.iter().enumerate() {
            if t.assignee == user {
                entries.push((label.clone(), ListEntry::Thread(i)));
            }
        }
    }
    entries
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

const RESCAN_DEBOUNCE: Duration = Duration::from_millis(250);

fn spawn_fs_watcher(
    root: &Path,
) -> anyhow::Result<(RecommendedWatcher, Receiver<notify::Result<notify::Event>>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

/// Gitignore matcher for rescan events, mirroring the initial scan's walker
/// (which honors .gitignore and .fazignore natively). Root-level files only.
fn build_gitignore(root: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    builder.add(root.join(".gitignore"));
    builder.add(root.join(".fazignore"));
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Never rescan on churn from these, regardless of gitignore.
fn is_rescan_denylisted(rel: &Path) -> bool {
    rel.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".git" | ".faz" | "target" | "node_modules" | ".direnv")
        )
    }) || rel
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("result"))
}

/// Exponential backoff for watcher respawns: 500ms doubling to a 30s cap.
fn restart_delay(attempt: u32) -> Duration {
    let base = Duration::from_millis(500);
    let cap = Duration::from_secs(30);
    base.saturating_mul(2u32.saturating_pow(attempt.min(16)))
        .min(cap)
}

/// File lines -> context rows, with each (start, end, active, label) range
/// of discussion comment lines collapsed to a single marker row. Line
/// numbers are real file numbers, so gaps show where discussions live.
/// Returns the rows and the index of the active marker.
fn build_context_rows(
    lines: &[String],
    ranges: &[(usize, usize, bool, String)],
) -> (Vec<ContextRow>, usize) {
    let mut rows = Vec::with_capacity(lines.len());
    let mut active_row = 0;
    let mut lineno = 1usize;
    while lineno <= lines.len() {
        if let Some((_, end, active, label)) = ranges.iter().find(|r| r.0 == lineno) {
            if *active {
                active_row = rows.len();
            }
            rows.push(ContextRow::Marker {
                active: *active,
                label: label.clone(),
            });
            lineno = end + 1;
        } else {
            rows.push(ContextRow::Code {
                number: lineno,
                text: lines[lineno - 1].clone(),
            });
            lineno += 1;
        }
    }
    (rows, active_row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("code line {i}")).collect()
    }

    #[test]
    fn context_rows_collapse_ranges_to_markers() {
        // 8 lines; a discussion occupies lines 3-5, another line 7.
        let ranges = vec![
            (3, 5, true, "CR alice".to_string()),
            (7, 7, false, "CR bob".to_string()),
        ];
        let (rows, active) = build_context_rows(&lines(8), &ranges);
        assert_eq!(rows.len(), 6); // 8 lines - 4 hidden + 2 markers
        assert_eq!(
            rows[0],
            ContextRow::Code {
                number: 1,
                text: "code line 1".into()
            }
        );
        assert_eq!(
            rows[2],
            ContextRow::Marker {
                active: true,
                label: "CR alice".into()
            }
        );
        // Real line numbers resume after the gap.
        assert_eq!(
            rows[3],
            ContextRow::Code {
                number: 6,
                text: "code line 6".into()
            }
        );
        assert_eq!(
            rows[4],
            ContextRow::Marker {
                active: false,
                label: "CR bob".into()
            }
        );
        assert_eq!(
            rows[5],
            ContextRow::Code {
                number: 8,
                text: "code line 8".into()
            }
        );
        assert_eq!(active, 2);
    }

    #[test]
    fn context_rows_handle_adjacent_ranges_and_eof() {
        let ranges = vec![
            (1, 2, false, "CR a".to_string()),
            (3, 4, true, "CR b".to_string()),
        ];
        let (rows, active) = build_context_rows(&lines(4), &ranges);
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0], ContextRow::Marker { active: false, .. }));
        assert!(matches!(rows[1], ContextRow::Marker { active: true, .. }));
        assert_eq!(active, 1);
    }

    #[test]
    fn entries_group_by_assignee_yours_first_then_alphabetical() {
        use crate::review::{Kind, Orphan, ReviewState, Thread};
        use std::path::PathBuf;
        let thread = |assignee: &str, kind: Kind| Thread {
            kind,
            assignee: assignee.into(),
            author: assignee.into(),
            file: PathBuf::from("f.rs"),
            line: 1,
            last_line: 1,
            indent: String::new(),
            leader: "//".into(),
            body: "x".into(),
            replies: vec![],
        };
        let review = ReviewState {
            me: "mia".into(),
            // scanner order: kind precedence first
            threads: vec![
                thread("zara", Kind::Cr),
                thread("mia", Kind::Cr),
                thread("alice", Kind::CrSoon),
                thread("mia", Kind::CrLater),
            ],
            orphans: vec![Orphan {
                user: "bob".into(),
                text: "stray".into(),
                file: PathBuf::from("f.rs"),
                line: 9,
            }],
        };
        let labels: Vec<String> = group_entries(&review).into_iter().map(|(s, _)| s).collect();
        assert_eq!(
            labels,
            vec!["Problems", "mia (you)", "mia (you)", "alice", "zara"]
        );

        // No identity: no (you) group, everyone alphabetical.
        let anon = ReviewState { me: String::new(), ..review };
        let labels: Vec<String> = group_entries(&anon).into_iter().map(|(s, _)| s).collect();
        assert_eq!(labels, vec!["Problems", "alice", "mia", "mia", "zara"]);
    }

    #[test]
    fn restart_backoff_doubles_to_cap() {
        assert_eq!(restart_delay(0), Duration::from_millis(500));
        assert_eq!(restart_delay(1), Duration::from_secs(1));
        assert_eq!(restart_delay(3), Duration::from_secs(4));
        assert_eq!(restart_delay(6), Duration::from_secs(30)); // 32s capped
        assert_eq!(restart_delay(60), Duration::from_secs(30));
    }

    #[test]
    fn context_rows_without_ranges_are_plain_code() {
        let (rows, _) = build_context_rows(&lines(3), &[]);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| matches!(r, ContextRow::Code { .. })));
    }
}

/// PTY dimensions from terminal dimensions, minus the TUI chrome
/// (header, footer, pane borders).
fn pty_size(rows: u16, cols: u16) -> (u16, u16) {
    (
        rows.saturating_sub(4).max(4),
        cols.saturating_sub(2).max(20),
    )
}
