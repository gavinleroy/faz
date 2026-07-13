//! The JSON the SPA renders: the whole review + watcher state in one
//! document, with comment markdown already rendered to sanitized HTML
//! (comment text is untrusted for a browser — raw HTML never passes).

use serde::Serialize;

use crate::core::engine::{Engine, WatcherStatus};
use crate::core::group::{self, group_entries, ListEntry};
use crate::core::review::{Kind, Orphan, Thread};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    project: Option<String>,
    identity: Option<Identity>,
    attention: usize,
    watcher: WatcherInfo,
    groups: Vec<Group>,
    log_seq: u64,
}

#[derive(Serialize)]
pub struct Identity {
    name: String,
    source: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WatcherInfo {
    /// "none" (no manifest) | "running" | "exited"
    state: &'static str,
    code: Option<u32>,
    attempt: u32,
    /// Set while a respawn is scheduled; the client counts it down.
    restart_in_ms: Option<u64>,
}

#[derive(Serialize)]
struct Group {
    label: String,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Entry {
    #[serde(rename_all = "camelCase")]
    Orphan {
        user: String,
        file: String,
        line: usize,
        title: String,
        html: String,
    },
    #[serde(rename_all = "camelCase")]
    Thread {
        kind: Kind,
        author: String,
        assignee: String,
        file: String,
        line: usize,
        title: String,
        /// Your name is somewhere in this thread's markers.
        concerns: bool,
        /// Only the owner or the assignee may complete.
        can_complete: bool,
        /// Body first, then replies, in order.
        messages: Vec<Message>,
    },
}

#[derive(Serialize)]
struct Message {
    user: String,
    mine: bool,
    html: String,
}

pub fn build(engine: &Engine, identity: Option<&(String, String)>) -> Snapshot {
    let review = &engine.review;
    let me = review.me.as_str();
    let mut groups: Vec<Group> = Vec::new();
    for (label, entry) in group_entries(review) {
        if groups.last().map(|g| g.label.as_str()) != Some(label.as_str()) {
            groups.push(Group {
                label: label.clone(),
                entries: Vec::new(),
            });
        }
        let entry = match entry {
            ListEntry::Orphan(i) => orphan_entry(&review.orphans[i]),
            ListEntry::Thread(i) => thread_entry(&review.threads[i], me),
        };
        groups.last_mut().unwrap().entries.push(entry);
    }
    Snapshot {
        project: engine.manifest.as_ref().map(|m| m.name.clone()),
        identity: identity.map(|(name, source)| Identity {
            name: name.clone(),
            source: source.clone(),
        }),
        attention: group::attention_count(review),
        watcher: watcher_info(engine),
        groups,
        log_seq: engine.log_seq(),
    }
}

fn watcher_info(engine: &Engine) -> WatcherInfo {
    match engine.status {
        WatcherStatus::NotConfigured => WatcherInfo {
            state: "none",
            code: None,
            attempt: 0,
            restart_in_ms: None,
        },
        WatcherStatus::Running => WatcherInfo {
            state: "running",
            code: None,
            attempt: 0,
            restart_in_ms: None,
        },
        WatcherStatus::Exited(code) => WatcherInfo {
            state: "exited",
            code,
            attempt: engine.restart_attempts,
            restart_in_ms: engine.next_restart_at.map(|at| {
                at.saturating_duration_since(std::time::Instant::now())
                    .as_millis() as u64
            }),
        },
    }
}

fn orphan_entry(o: &Orphan) -> Entry {
    Entry::Orphan {
        user: o.user.clone(),
        file: o.file.display().to_string(),
        line: o.line,
        title: o.text.lines().next().unwrap_or("").to_string(),
        html: md_html(&o.text),
    }
}

fn thread_entry(t: &Thread, me: &str) -> Entry {
    let signed_in = !me.is_empty();
    let mut messages = vec![Message {
        user: t.author.clone(),
        mine: signed_in && t.author == me,
        html: md_html(&t.body),
    }];
    for r in &t.replies {
        messages.push(Message {
            user: r.user.clone(),
            mine: signed_in && r.user == me,
            html: md_html(&r.text),
        });
    }
    Entry::Thread {
        kind: t.kind,
        author: t.author.clone(),
        assignee: t.assignee.clone(),
        file: t.file.display().to_string(),
        line: t.line,
        title: t.body.lines().next().unwrap_or("").to_string(),
        concerns: signed_in && t.concerns(me),
        can_complete: signed_in && (t.author == me || t.assignee == me),
        messages,
    }
}

/// Comment markdown -> HTML. Raw HTML blocks/inlines are demoted to text
/// (pulldown would otherwise pass them straight through — an XSS vector,
/// since comments come from arbitrary repo files).
fn md_html(text: &str) -> String {
    use pulldown_cmark::{html, Event, Options, Parser};
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    let parser = Parser::new_ext(text, options).map(|event| match event {
        Event::Html(s) => Event::Text(s),
        Event::InlineHtml(s) => Event::Text(s),
        event => event,
    });
    let mut out = String::new();
    html::push_html(&mut out, parser);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_renders_inline_code_and_lists() {
        let html = md_html("fix `unescape()`\n\n- a\n- b");
        assert!(html.contains("<code>unescape()</code>"));
        assert!(html.contains("<li>a</li>"));
    }

    #[test]
    fn raw_html_never_passes_through() {
        for sneaky in [
            "<script>alert(1)</script>",
            "hello <img src=x onerror=alert(1)> there",
        ] {
            let html = md_html(sneaky);
            assert!(!html.contains("<script"), "script escaped: {html}");
            assert!(!html.contains("<img"), "img escaped: {html}");
        }
    }
}
