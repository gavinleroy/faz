//! `faz status` — the CI gate for the invariant that CRs never reach main.
//!
//! Exit code 1 while anything is due now: CRs, XCRs (addressed, but their
//! reporter hasn't removed them yet), and comments crs can't parse.
//! `CR-soon`/`CR-someday` are not reported at all: per their tiers they block
//! nothing, so status has nothing to say about them.

use std::collections::BTreeMap;
use std::path::Path;

use crate::core::review::{self, Priority, ReviewState, Status};

pub struct Summary {
    /// user -> number of items they must act on. CRs that name nobody and
    /// invalid ones block without appearing here.
    pub actions: BTreeMap<String, usize>,
    pub crs: usize,
    pub xcrs: usize,
    pub invalid: usize,
}

impl Summary {
    pub fn blocking(&self) -> usize {
        self.crs + self.xcrs + self.invalid
    }
}

pub fn summarize(state: &ReviewState) -> Summary {
    let mut summary = Summary {
        actions: BTreeMap::new(),
        crs: 0,
        xcrs: 0,
        invalid: state.invalid.len(),
    };
    for t in &state.threads {
        if t.priority() != Priority::Now {
            continue;
        }
        match t.status {
            Status::Cr => summary.crs += 1,
            Status::Xcr => summary.xcrs += 1,
        }
        if let Some(user) = t.assignee() {
            *summary.actions.entry(user.to_string()).or_default() += 1;
        }
    }
    summary
}

/// Stable, line-oriented: bots extract users from the `  <user>: <n>` lines.
pub fn render_human(s: &Summary) -> String {
    if s.blocking() == 0 {
        return "no open reviews\n".to_string();
    }
    let mut out = format!(
        "open reviews: {} ({} CR, {} XCR, {} invalid)\n",
        s.blocking(),
        s.crs,
        s.xcrs,
        s.invalid
    );
    for (user, n) in &s.actions {
        out.push_str(&format!("  {user}: {n}\n"));
    }
    out
}

pub fn render_json(s: &Summary) -> String {
    serde_json::json!({
        "open": s.blocking(),
        "cr": s.crs,
        "xcr": s.xcrs,
        "invalid": s.invalid,
        "actions": s.actions,
    })
    .to_string()
}

/// Returns the process exit code.
pub fn run(root: &Path, json: bool) -> anyhow::Result<i32> {
    let state = review::scan(root)?;
    let summary = summarize(&state);
    if json {
        println!("{}", render_json(&summary));
    } else {
        print!("{}", render_human(&summary));
    }
    // On stderr, so the stdout formats above stay stable.
    for i in &state.invalid {
        eprintln!("{}:{}: {}", i.file.display(), i.line, i.problem);
    }
    Ok(i32::from(summary.blocking() > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::review::{test_thread, Invalid};

    #[test]
    fn soon_and_someday_are_invisible_to_status() {
        let s = summarize(&ReviewState {
            threads: vec![
                test_thread("CR-soon", "a", Some("b")),
                test_thread("CR-someday", "b", None),
            ],
            ..ReviewState::default()
        });
        assert_eq!(s.blocking(), 0);
        assert!(s.actions.is_empty());
        assert_eq!(render_human(&s), "no open reviews\n");
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&s)).unwrap();
        assert_eq!(parsed["open"], 0);
    }

    #[test]
    fn everything_due_now_blocks_and_names_who_acts() {
        let s = summarize(&ReviewState {
            threads: vec![
                test_thread("CR", "alice", Some("bob")),
                test_thread("CR", "dave", None),
                test_thread("XCR", "carol", Some("bob")),
                test_thread("XCR-soon", "carol", None),
            ],
            invalid: vec![Invalid {
                problem: "p".into(),
                text: "stray".into(),
                file: "f.rs".into(),
                line: 9,
                last_line: 9,
            }],
            ..ReviewState::default()
        });
        assert_eq!(s.blocking(), 5);
        assert_eq!(s.actions["bob"], 1); // still to address
        assert_eq!(s.actions["carol"], 2); // hers to look at again
        assert_eq!(s.actions.len(), 2); // alice waits; dave's names nobody
        let human = render_human(&s);
        assert!(human.contains("open reviews: 5 (2 CR, 2 XCR, 1 invalid)"));
        assert!(human.contains("  bob: 1\n"));
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&s)).unwrap();
        assert_eq!(parsed["xcr"], 2);
        assert_eq!(parsed["actions"]["carol"], 2);
    }
}
