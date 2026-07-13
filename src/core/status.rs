//! `faz status` — the CI gate for the invariant that CRs never reach main.
//!
//! Exit code 1 when open reviews block (CR threads or orphan XCRs), 0 when
//! clean. `CR-soon`/`CR-later` are not reported at all: per their tiers they
//! block nothing, so status has nothing to say about them.

use std::collections::BTreeMap;
use std::path::Path;

use crate::core::review::{self, Kind, ReviewState};

pub struct Summary {
    /// user -> number of items they must act on (CR assignees + orphan authors).
    pub actions: BTreeMap<String, usize>,
    pub crs: usize,
    pub orphans: usize,
}

impl Summary {
    pub fn blocking(&self) -> usize {
        self.crs + self.orphans
    }
}

pub fn summarize(state: &ReviewState) -> Summary {
    let mut summary = Summary {
        actions: BTreeMap::new(),
        crs: 0,
        orphans: 0,
    };
    for t in state.threads.iter().filter(|t| t.kind == Kind::Cr) {
        summary.crs += 1;
        *summary.actions.entry(t.assignee.clone()).or_default() += 1;
    }
    for o in &state.orphans {
        summary.orphans += 1;
        *summary.actions.entry(o.user.clone()).or_default() += 1;
    }
    summary
}

/// Stable, line-oriented: bots extract users from the `  <user>: <n>` lines.
pub fn render_human(s: &Summary) -> String {
    let mut out = String::new();
    if s.blocking() == 0 {
        out.push_str("no open reviews\n");
    } else {
        out.push_str(&format!(
            "open reviews: {} ({} CR, {} orphan XCR)\n",
            s.blocking(),
            s.crs,
            s.orphans
        ));
        for (user, n) in &s.actions {
            out.push_str(&format!("  {user}: {n}\n"));
        }
    }
    out
}

pub fn render_json(s: &Summary) -> String {
    serde_json::json!({
        "open": s.blocking(),
        "cr": s.crs,
        "orphans": s.orphans,
        "actions": s.actions,
    })
    .to_string()
}

/// Returns the process exit code.
pub fn run(root: &Path, json: bool) -> i32 {
    let state = review::scan(root);
    let summary = summarize(&state);
    if json {
        println!("{}", render_json(&summary));
    } else {
        print!("{}", render_human(&summary));
    }
    if summary.blocking() > 0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::review::{Orphan, Reply, Thread};
    use std::path::PathBuf;

    fn thread(kind: Kind, author: &str, assignee: &str) -> Thread {
        Thread {
            kind,
            assignee: assignee.into(),
            author: author.into(),
            file: PathBuf::from("f.rs"),
            line: 1,
            last_line: 1,
            indent: String::new(),
            leader: "//".into(),
            body: "x".into(),
            replies: Vec::<Reply>::new(),
        }
    }

    fn state(threads: Vec<Thread>, orphans: Vec<Orphan>) -> ReviewState {
        ReviewState {
            me: "me".into(),
            threads,
            orphans,
        }
    }

    #[test]
    fn soon_and_later_are_invisible_to_status() {
        let s = summarize(&state(
            vec![
                thread(Kind::CrSoon, "a", "a"),
                thread(Kind::CrLater, "b", "b"),
            ],
            vec![],
        ));
        assert_eq!(s.blocking(), 0);
        assert!(s.actions.is_empty());
        assert_eq!(render_human(&s), "no open reviews\n");
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&s)).unwrap();
        assert_eq!(parsed["open"], 0);
        assert!(parsed.get("cr_soon").is_none());
    }

    #[test]
    fn crs_and_orphans_block_and_attribute_actions() {
        let s = summarize(&state(
            vec![
                thread(Kind::Cr, "alice", "bob"),
                thread(Kind::Cr, "bob", "bob"),
                thread(Kind::CrLater, "dave", "dave"),
            ],
            vec![Orphan {
                user: "carol".into(),
                text: "stray".into(),
                file: PathBuf::from("f.rs"),
                line: 9,
            }],
        ));
        assert_eq!(s.blocking(), 3);
        assert_eq!(s.actions["bob"], 2); // assignee of both CRs
        assert_eq!(s.actions["carol"], 1); // must fix her orphan
        assert!(!s.actions.contains_key("alice")); // author with no action
        let human = render_human(&s);
        assert!(human.contains("open reviews: 3 (2 CR, 1 orphan XCR)"));
        assert!(human.contains("  bob: 2\n"));
        assert!(human.contains("  carol: 1\n"));
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&s)).unwrap();
        assert_eq!(parsed["open"], 3);
        assert_eq!(parsed["actions"]["bob"], 2);
    }
}
