use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use ratatui_themes::{ThemeName, ThemePalette};
use textwrap::core::display_width;
use tui_markdown::{Options as MdOptions, StyleSheet};

use crate::core::context::ContextRow;
use crate::core::engine::WatcherStatus;
use crate::core::group::ListEntry;
use std::collections::BTreeSet;

use crate::core::review::{Priority, Status, Thread};
use crate::tui::app::{App, ContextView, Window};

/// tui-markdown's defaults are hardcoded for dark terminals (code is
/// white-on-black, H1 sits on a cyan background). Feed it the active palette
/// instead so markdown harmonizes with every theme.
#[derive(Clone, Debug)]
struct MdTheme {
    accent: Color,
    selection: Color,
    muted: Color,
    info: Color,
    fg: Color,
}

impl From<&ThemePalette> for MdTheme {
    fn from(p: &ThemePalette) -> Self {
        Self {
            accent: p.accent,
            selection: p.selection,
            muted: p.muted,
            info: p.info,
            fg: p.fg,
        }
    }
}

impl StyleSheet for MdTheme {
    fn heading(&self, _level: u8) -> Style {
        Style::new().fg(self.accent).add_modifier(Modifier::BOLD)
    }

    fn code(&self) -> Style {
        Style::new().fg(self.fg).bg(self.selection)
    }

    fn link(&self) -> Style {
        Style::new()
            .fg(self.info)
            .add_modifier(Modifier::UNDERLINED)
    }

    fn blockquote(&self) -> Style {
        Style::new().fg(self.muted).add_modifier(Modifier::ITALIC)
    }

    fn heading_meta(&self) -> Style {
        Style::new().fg(self.muted)
    }

    fn metadata_block(&self) -> Style {
        Style::new().fg(self.muted)
    }
}

fn base(p: &ThemePalette) -> Style {
    Style::default().bg(p.bg).fg(p.fg)
}

fn bordered(title: String, p: &ThemePalette) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(p.muted))
        .title(title)
        .style(base(p))
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    // Paint the theme background across the whole frame first.
    let p = app.theme.palette();
    frame.render_widget(Block::default().style(base(&p)), frame.area());

    // Set again by render_discussions when the inline panel is shown; a
    // stale rect must not keep routing wheel events after a resize/switch.
    app.side_ctx_rect = None;

    render_header(frame, header, app);
    match app.window {
        Window::Discussions => render_discussions(frame, body, app),
        Window::Building => render_building(frame, body, app),
    }
    render_footer(frame, footer, app);

    if app.context_view.is_some() {
        render_context(frame, body, app);
    }
    if let Some((sel, _)) = app.theme_picker {
        render_theme_picker(frame, body, sel, &app.theme.palette());
    }
}

/// Full-body read-only overlay: the code around the selected discussion,
/// with every discussion collapsed to a 💬 marker (accent = the one you're
/// reading, muted = others).
fn render_context(frame: &mut Frame, area: Rect, app: &mut App) {
    let p = app.theme.palette();
    let Some(cv) = &mut app.context_view else {
        return;
    };
    let overlay = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    frame.render_widget(Clear, overlay);
    render_context_body(frame, overlay, cv, &p);
}

/// Shared body of the context views: border, center-on-first-render,
/// scroll clamp, and the marker/code row styling.
fn render_context_body(frame: &mut Frame, area: Rect, cv: &mut ContextView, p: &ThemePalette) {
    let block = bordered(cv.title.clone(), p);
    let inner = block.inner(area);
    let inner_h = inner.height as usize;
    let inner_w = inner.width as usize;

    if cv.scroll == usize::MAX {
        cv.scroll = cv.active_row.saturating_sub(inner_h / 2);
    }
    cv.scroll = cv.scroll.min(cv.rows.len().saturating_sub(inner_h));
    cv.view_height = inner_h as u16;

    let lines: Vec<Line> = cv
        .rows
        .iter()
        .skip(cv.scroll)
        .take(inner_h)
        .map(|row| match row {
            ContextRow::Code { number, text } => Line::from(vec![
                Span::styled(format!("{number:>5} │ "), Style::default().fg(p.muted)),
                Span::raw(text.clone()),
            ]),
            // The discussion being read: a full-width warning-colored band —
            // unmissable, and the color comes from the person's theme.
            ContextRow::Marker {
                active: true,
                label,
            } => {
                let text = format!("  💬 {label} — this discussion");
                let pad = " ".repeat(inner_w.saturating_sub(display_width(&text)));
                Line::from(Span::styled(
                    format!("{text}{pad}"),
                    Style::default()
                        .fg(p.bg)
                        .bg(p.warning)
                        .add_modifier(Modifier::BOLD),
                ))
            }
            // Other discussions recede: muted and italic.
            ContextRow::Marker {
                active: false,
                label,
            } => Line::from(Span::styled(
                format!("      💬 {label}"),
                Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
            )),
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Centered overlay listing every theme by name; the selection is already
/// applied to the whole frame (live preview), Enter keeps it, Esc reverts.
fn render_theme_picker(frame: &mut Frame, area: Rect, sel: usize, p: &ThemePalette) {
    let all = ThemeName::all();
    let height = (all.len() as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(3);
    let width = 38u16.min(area.width.saturating_sub(2));
    let overlay = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, overlay);
    let block = bordered(" Theme ".to_string(), p);
    let inner_h = block.inner(overlay).height as usize;

    let lines: Vec<Line> = all
        .iter()
        .enumerate()
        .map(|(idx, name)| {
            let tag = if ratatui_themes::Theme::new(*name).is_light() {
                "light"
            } else {
                "dark "
            };
            let style = if idx == sel {
                Style::default()
                    .bg(p.selection)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            Line::from(vec![
                Span::styled(format!(" {tag} "), Style::default().fg(p.muted)),
                Span::raw(name.display_name().to_string()),
            ])
            .style(style)
        })
        .collect();
    let scroll = (sel + 1).saturating_sub(inner_h) as u16;
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll, 0)).block(block),
        overlay,
    );
}

fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let p = app.theme.palette();
    let tab = |label: &str, active: bool| {
        if active {
            Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(p.bg)
                    .bg(p.accent)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(format!(" {label} "), Style::default().fg(p.muted))
        }
    };
    let project = app
        .engine
        .manifest
        .as_ref()
        .map(|m| format!("  {}", m.name))
        .unwrap_or_default();
    // How many discussions need you, visible from any window.
    let attention = app.attention_count();
    let badge = if attention > 0 {
        Span::styled(
            format!(" ●{attention} "),
            Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::raw(" ")
    };
    let line = Line::from(vec![
        tab("Discussions", app.window == Window::Discussions),
        badge,
        tab("Building", app.window == Window::Building),
        Span::styled(project, Style::default().fg(p.muted)),
    ]);
    frame.render_widget(Paragraph::new(line).style(base(&p)), area);
}

fn label_span(thread: &Thread, p: &ThemePalette) -> Span<'static> {
    let color = match (thread.status, thread.priority()) {
        (Status::Xcr, _) => p.success,
        (Status::Cr, Priority::Now) => p.error,
        (Status::Cr, Priority::Soon) => p.warning,
        (Status::Cr, Priority::Someday) => p.info,
    };
    Span::styled(
        format!("{:<10}", thread.label()),
        Style::default().fg(color),
    )
}

fn location(thread: &Thread) -> String {
    format!("{}:{}", thread.file.display(), thread.line)
}

fn title_of(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

// CR-soon gavinleroy: the 120-column threshold for side-by-side vs stacked
//   Discussions is hardcoded below. Config knob, runtime toggle, or is
//   width-detection final?

/// Below this width the list/chat split stacks vertically.
const WIDE_LAYOUT_MIN_COLS: u16 = 120;

/// At this width the layout gains an inline context panel, so a discussion
/// and its code are side-by-side without the `x` overlay round-trip.
const CONTEXT_PANEL_MIN_COLS: u16 = 160;

fn render_discussions(frame: &mut Frame, area: Rect, app: &mut App) {
    let (list_area, chat_area, ctx_area) = if area.width >= CONTEXT_PANEL_MIN_COLS {
        let [l, c, x] = Layout::horizontal([
            Constraint::Length(46),
            Constraint::Fill(3),
            Constraint::Fill(2),
        ])
        .areas(area);
        (l, c, Some(x))
    } else if area.width < WIDE_LAYOUT_MIN_COLS {
        let [l, c] = Layout::vertical([Constraint::Percentage(35), Constraint::Min(0)]).areas(area);
        (l, c, None)
    } else {
        let [l, c] = Layout::horizontal([Constraint::Length(46), Constraint::Min(0)]).areas(area);
        (l, c, None)
    };
    if let Some(ctx_area) = ctx_area {
        render_side_context(frame, ctx_area, app);
    }

    // The unified list: Problems, then threads with your name in a marker,
    // then everything else (CR > CR-soon > CR-someday inside each group).
    let p = app.theme.palette();
    // Who faz thinks you are, always visible; unset identity says so loudly.
    let me_label = if app.engine.review.me.is_empty() {
        " Discussions — no identity (set FAZ_USER) ".to_string()
    } else {
        format!(" Discussions — {} ", app.engine.review.me)
    };
    let block = bordered(me_label, &p);
    let inner = block.inner(list_area);
    let entries = app.disc_entries();
    if entries.is_empty() {
        let empty = Paragraph::new("No CR discussions in this project.")
            .style(Style::default().fg(p.muted))
            .block(block);
        frame.render_widget(empty, list_area);
    } else {
        let mut lines: Vec<Line> = Vec::new();
        let mut selected_row = 0;
        let mut last_section = "";
        for (idx, (section, entry)) in entries.iter().enumerate() {
            if section != last_section {
                last_section = section;
                lines.push(Line::from(Span::styled(
                    section.to_string(),
                    Style::default()
                        .fg(p.accent)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                )));
            }
            let selected = idx == app.disc_sel;
            if selected {
                selected_row = lines.len();
            }
            let row_style = if selected {
                Style::default().bg(p.selection)
            } else {
                Style::default()
            };
            let line = match entry {
                ListEntry::Invalid(i) => {
                    let o = &app.engine.review.invalid[*i];
                    Line::from(vec![
                        Span::styled("✗ ", Style::default().fg(p.error)),
                        Span::styled(
                            format!("invalid: {}", title_of(&o.text)),
                            Style::default().fg(p.error),
                        ),
                    ])
                    .style(row_style)
                }
                ListEntry::Thread(i) => {
                    let t = &app.engine.review.threads[*i];
                    // The attention dot: your name is in this thread's
                    // markers — it follows the thread into any group.
                    let dot = if t.concerns(&app.engine.review.me) {
                        Span::styled("● ", Style::default().fg(p.warning))
                    } else {
                        Span::raw("  ")
                    };
                    Line::from(vec![
                        dot,
                        label_span(t, &p),
                        Span::raw(format!(" {}  {}", t.reporter, title_of(&t.body))),
                    ])
                    .style(row_style)
                }
            };
            lines.push(line);
        }
        let scroll = (selected_row + 1).saturating_sub(inner.height as usize) as u16;
        frame.render_widget(
            Paragraph::new(lines).scroll((scroll, 0)).block(block),
            list_area,
        );
    }

    // Chat view of the selected thread, with a reply editor at the bottom.
    let chat_block = bordered(" Thread ".to_string(), &p);
    let inner = chat_block.inner(chat_area);

    // The editor's height drives the layout split: it grows with the wrapped
    // draft, capped at half the pane (the textarea scrolls internally beyond).
    let input_h = app
        .compose
        .as_ref()
        .map_or(1, |editor| {
            let w = (inner.width as usize).max(10);
            editor
                .lines()
                .iter()
                .map(|l| 1 + display_width(l) / w)
                .sum::<usize>() as u16
        })
        .clamp(1, (inner.height / 2).max(1));
    let [msg_area, input_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(input_h)]).areas(inner);

    let selected = app.disc_entries().get(app.disc_sel).map(|(_, e)| *e);
    let lines = match selected {
        Some(ListEntry::Thread(i)) => {
            let thread = &app.engine.review.threads[i];
            let review = &app.engine.review;
            chat_lines(
                thread,
                &review.me,
                &review.known_users(),
                msg_area.width,
                &p,
            )
        }
        // Nothing to chat about: explain instead.
        Some(ListEntry::Invalid(i)) => {
            let o = &app.engine.review.invalid[i];
            vec![
                Line::from(Span::styled(
                    format!("✗ invalid CR   {}:{}", o.file.display(), o.line),
                    Style::default().fg(p.error),
                )),
                Line::default(),
                Line::raw(format!("“{}”", title_of(&o.text))),
                Line::default(),
                Line::from(Span::styled(
                    o.problem.clone(),
                    Style::default().fg(p.muted),
                )),
                Line::from(Span::styled(
                    "Fix or reword it — e opens $EDITOR, x shows context.",
                    Style::default().fg(p.muted),
                )),
            ]
        }
        None => {
            frame.render_widget(chat_block, chat_area);
            return;
        }
    };
    let is_thread = matches!(selected, Some(ListEntry::Thread(_)));
    frame.render_widget(chat_block, chat_area);

    // Newest messages pin to the bottom; PgUp/PgDn moves chat_scroll lines up
    // from there. Clamp here, where the real viewport size is known.
    let max_scroll = if is_thread {
        lines.len().saturating_sub(msg_area.height as usize)
    } else {
        0
    };
    app.chat_scroll = app.chat_scroll.min(max_scroll);
    app.chat_view_height = msg_area.height;
    let scroll = (max_scroll - app.chat_scroll) as u16;
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), msg_area);

    let more_above = app.chat_scroll < max_scroll;
    match &app.compose {
        Some(editor) => frame.render_widget(editor, input_area),
        None => {
            let hint = Line::from(Span::styled(
                if !is_thread {
                    "e $EDITOR · x context"
                } else if more_above {
                    "r to reply · PgUp for history"
                } else {
                    "r to reply"
                },
                Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
            ));
            frame.render_widget(Paragraph::new(hint), input_area);
        }
    }
}

/// The inline context panel: the `x` overlay's content, kept in sync with
/// the selected discussion. Wheel-scrollable; `x` still opens the overlay.
fn render_side_context(frame: &mut Frame, area: Rect, app: &mut App) {
    let p = app.theme.palette();
    app.side_ctx_rect = Some(area);
    match app.ensure_side_context() {
        Some(cv) => render_context_body(frame, area, cv, &p),
        None => frame.render_widget(bordered(" Context ".to_string(), &p), area),
    }
}

fn chat_lines(
    thread: &Thread,
    me: &str,
    known: &BTreeSet<&str>,
    width: u16,
    p: &ThemePalette,
) -> Vec<Line<'static>> {
    let wrap_width = ((width as usize).saturating_mul(7) / 10).max(20);
    let mut lines: Vec<Line> = Vec::new();

    let who = match &thread.recipient {
        Some(recipient) => format!("{} → {recipient}", thread.reporter),
        None => thread.reporter.clone(),
    };
    lines.push(Line::from(vec![
        label_span(thread, p),
        Span::raw(" "),
        Span::styled(
            format!("{}   {}", who, location(thread)),
            Style::default().fg(p.muted),
        ),
    ]));
    lines.push(Line::default());

    let mut push_message = |sender: &str, text: &str| {
        let mine = sender == me;
        let align = if mine {
            Alignment::Right
        } else {
            Alignment::Left
        };
        // Outlined rounded bubble (iMessage-style), not a color fill.
        let border = if mine {
            Style::default().fg(p.accent)
        } else {
            Style::default().fg(p.muted)
        };
        lines.push(
            Line::from(Span::styled(
                sender.to_string(),
                Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
            ))
            .alignment(align),
        );
        // Comment text is markdown: render it styled (with theme-mapped
        // styles), then wrap the styled lines to the bubble width.
        let rendered = tui_markdown::from_str_with_options(text, &MdOptions::new(MdTheme::from(p)));
        let mut pieces: Vec<Line<'static>> = Vec::new();
        for line in &rendered.lines {
            pieces.extend(wrap_styled_line(line, wrap_width));
        }
        if pieces.is_empty() {
            pieces.push(Line::default());
        }
        let w = pieces.iter().map(line_width).max().unwrap_or(0);
        lines.push(
            Line::from(Span::styled(format!("╭{}╮", "─".repeat(w + 2)), border)).alignment(align),
        );
        for piece in pieces {
            let pad = " ".repeat(w - line_width(&piece));
            let style = piece.style;
            let mut spans = vec![Span::styled("│ ", border)];
            spans.extend(piece.spans);
            spans.push(Span::raw(pad));
            spans.push(Span::styled(" │", border));
            lines.push(Line::from(spans).style(style).alignment(align));
        }
        lines.push(
            Line::from(Span::styled(format!("╰{}╯", "─".repeat(w + 2)), border)).alignment(align),
        );
        lines.push(Line::default());
    };

    for message in thread.messages(known) {
        push_message(&message.user, &message.text);
    }
    lines
}

fn line_width(line: &Line) -> usize {
    line.spans.iter().map(|s| display_width(&s.content)).sum()
}

/// Wrap a styled Line into width-bounded owned Lines, preserving span styles
/// across the breaks (char-level; markdown output has no re-wrap semantics).
fn wrap_styled_line(line: &Line, width: usize) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;
    for span in &line.spans {
        let mut buf = String::new();
        for ch in span.content.chars() {
            let mut b = [0u8; 4];
            let cw = display_width(ch.encode_utf8(&mut b));
            if cur_w + cw > width && cur_w > 0 {
                if !buf.is_empty() {
                    cur.push(Span::styled(std::mem::take(&mut buf), span.style));
                }
                out.push(Line::from(std::mem::take(&mut cur)).style(line.style));
                cur_w = 0;
            }
            buf.push(ch);
            cur_w += cw;
        }
        if !buf.is_empty() {
            cur.push(Span::styled(buf, span.style));
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(Line::from(cur).style(line.style));
    }
    out
}

/// vt100 screen grid -> styled Lines, merging same-styled runs per row.
/// Default colors stay unset so the theme's base fg/bg shows through.
fn term_lines(screen: &vt100::Screen) -> Vec<Line<'static>> {
    fn convert(c: vt100::Color) -> Option<Color> {
        match c {
            vt100::Color::Default => None,
            vt100::Color::Idx(i) => Some(Color::Indexed(i)),
            vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
        }
    }
    let (rows, cols) = screen.size();
    let mut lines = Vec::with_capacity(rows as usize);
    for row in 0..rows {
        let mut spans: Vec<Span> = Vec::new();
        let mut run = String::new();
        let mut run_style = Style::default();
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut style = Style::default();
            if let Some(fg) = convert(cell.fgcolor()) {
                style = style.fg(fg);
            }
            if let Some(bg) = convert(cell.bgcolor()) {
                style = style.bg(bg);
            }
            for (on, m) in [
                (cell.bold(), Modifier::BOLD),
                (cell.italic(), Modifier::ITALIC),
                (cell.underline(), Modifier::UNDERLINED),
                (cell.inverse(), Modifier::REVERSED),
            ] {
                if on {
                    style = style.add_modifier(m);
                }
            }
            if style != run_style && !run.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut run), run_style));
            }
            run_style = style;
            let contents = cell.contents();
            if contents.is_empty() {
                run.push(' ');
            } else {
                run.push_str(contents);
            }
        }
        if !run.is_empty() {
            spans.push(Span::styled(run, run_style));
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn render_building(frame: &mut Frame, area: Rect, app: &App) {
    let p = app.theme.palette();
    let status = match app.engine.status {
        WatcherStatus::NotConfigured => " Building — no watcher (FAZ_MANIFEST unset) ".to_string(),
        WatcherStatus::Running => " Building — watcher running ".to_string(),
        WatcherStatus::Exited(code) => {
            let code = code.map(|c| format!(" ({c})")).unwrap_or_default();
            match app.engine.next_restart_at {
                Some(at) => {
                    let secs = at
                        .saturating_duration_since(std::time::Instant::now())
                        .as_secs()
                        + 1;
                    format!(
                        " Building — watcher exited{code} — restarting in {secs}s (attempt {}) ",
                        app.engine.restart_attempts
                    )
                }
                None => format!(" Building — watcher exited{code} "),
            }
        }
    };
    let block = bordered(status, &p);
    let inner_height = block.inner(area).height as usize;

    // The emulated terminal screen — clears, cursor moves, and colors behave
    // like a real terminal. Fallback: tail the ANSI-stripped ring buffer.
    let text: Vec<Line> = match app.engine.term_screen() {
        Some(screen) => term_lines(screen),
        None => app
            .engine
            .log
            .iter()
            .rev()
            .take(inner_height)
            .rev()
            .map(|l| Line::raw(l.plain.as_str()))
            .collect(),
    };
    frame.render_widget(Paragraph::new(text).block(block), area);
}

fn render_footer(frame: &mut Frame, area: Rect, app: &App) {
    let p = app.theme.palette();
    // A notice preempts the hints: appending it would get clipped on narrow
    // terminals, and it's the thing the user must see right now.
    if let Some(notice) = &app.notice {
        let line = Line::from(Span::styled(
            format!(" {notice}"),
            Style::default().fg(p.warning),
        ));
        frame.render_widget(Paragraph::new(line).style(base(&p)), area);
        return;
    }
    let hints = if app.context_view.is_some() {
        " ↑/↓ scroll · PgUp/Dn page · Esc/x close"
    } else if app.theme_picker.is_some() {
        " ↑/↓ preview · ⏎ keep · Esc revert"
    } else if app.compose.is_some() {
        if app.enhanced_keys {
            " ⇧⏎ send · ⏎ newline · arrows move · Esc cancel"
        } else {
            " Alt+⏎ send · ⏎ newline · arrows move · Esc cancel"
        }
    } else {
        match app.window {
            Window::Building => " ←/→ window · q quit",
            Window::Discussions => {
                " ←/→ · ↑/↓ · r reply · a addressed/reopen · x context · c complete · PgUp/Dn · ⏎ $EDITOR · q quit"
            }
        }
    };
    let line = Line::from(Span::styled(hints, Style::default().fg(p.muted)));
    frame.render_widget(Paragraph::new(line).style(base(&p)), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_lines_render_colors_and_honor_clears() {
        let mut parser = vt100::Parser::new(4, 20, 0);
        parser.process(b"old junk\r\n\x1b[31mred\x1b[0m plain");
        // A screen clear must erase "old junk" — the whole point of vt100.
        parser.process(b"\x1b[2J\x1b[H\x1b[1;32mgreenbold\x1b[0m rest");
        let lines = term_lines(parser.screen());
        let flat: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(flat[0].starts_with("greenbold rest"));
        assert!(!flat.iter().any(|l| l.contains("old junk")));
        // First span: green (indexed 2) + bold.
        let first = &lines[0].spans[0];
        assert_eq!(first.style.fg, Some(Color::Indexed(2)));
        assert!(first.style.add_modifier.contains(Modifier::BOLD));
    }
}
