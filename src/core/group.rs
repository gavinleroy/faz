//! Grouping and attention rules for the discussion list — shared by every
//! frontend so the web panel and the TUI agree on order and badges.

use crate::core::review::ReviewState;

/// One selectable row of the Discussions list, pointing into ReviewState.
#[derive(Clone, Copy)]
pub enum ListEntry {
    Orphan(usize),
    Thread(usize),
}

/// The unified Discussions list: Problems (orphan XCRs) first, then CRs
/// grouped by *assignee* — your group first, the rest alphabetically.
/// Threads arrive from the scanner ordered CR > CR-soon > CR-later.
pub fn group_entries(review: &ReviewState) -> Vec<(String, ListEntry)> {
    let me = review.me.as_str();
    let mut entries = Vec::new();
    for (i, _) in review.orphans.iter().enumerate() {
        entries.push(("Problems".to_string(), ListEntry::Orphan(i)));
    }
    let mut assignees: Vec<&str> = review.threads.iter().map(|t| t.assignee.as_str()).collect();
    assignees.sort_unstable();
    assignees.dedup();
    let yours = assignees
        .iter()
        .copied()
        .filter(|a| *a == me && !me.is_empty());
    let others = assignees.iter().copied().filter(|a| *a != me);
    for user in yours.chain(others) {
        let label = if user == me {
            format!("{user} (you)")
        } else {
            user.to_string()
        };
        for (i, t) in review.threads.iter().enumerate() {
            if t.assignee == user {
                entries.push((label.clone(), ListEntry::Thread(i)));
            }
        }
    }
    entries
}

/// Threads needing you + problems: the header badge count.
pub fn attention_count(review: &ReviewState) -> usize {
    let me = review.me.as_str();
    review.orphans.len() + review.threads.iter().filter(|t| t.concerns(me)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_group_by_assignee_yours_first_then_alphabetical() {
        use crate::core::review::{Kind, Orphan, ReviewState, Thread};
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
        let anon = ReviewState {
            me: String::new(),
            ..review
        };
        let labels: Vec<String> = group_entries(&anon).into_iter().map(|(s, _)| s).collect();
        assert_eq!(labels, vec!["Problems", "alice", "mia", "mia", "zara"]);
    }
}
