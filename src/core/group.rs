//! Grouping and attention rules for the discussion list — shared by every
//! frontend so the web panel and the TUI agree on order and badges.

use crate::core::review::ReviewState;

/// One selectable row of the Discussions list, pointing into ReviewState.
#[derive(Clone, Copy)]
pub enum ListEntry {
    Invalid(usize),
    Thread(usize),
}

/// The unified Discussions list: Problems (comments crs can't parse) first,
/// then CRs grouped by whose move it is — your group first, the rest
/// alphabetically, CRs that name nobody last. Threads arrive from the scanner
/// ordered by priority.
pub fn group_entries(review: &ReviewState) -> Vec<(String, ListEntry)> {
    let me = review.me.as_str();
    let mut entries = Vec::new();
    for (i, _) in review.invalid.iter().enumerate() {
        entries.push(("Problems".to_string(), ListEntry::Invalid(i)));
    }
    let is_me = |a: &Option<&str>| *a == Some(me) && !me.is_empty();
    let mut assignees: Vec<Option<&str>> = review.threads.iter().map(|t| t.assignee()).collect();
    assignees.sort_unstable_by_key(|a| (!is_me(a), a.is_none(), *a));
    assignees.dedup();
    for assignee in assignees {
        let label = match assignee {
            Some(user) if user == me => format!("{user} (you)"),
            Some(user) => user.to_string(),
            None => "Unassigned".to_string(),
        };
        for (i, t) in review.threads.iter().enumerate() {
            if t.assignee() == assignee {
                entries.push((label.clone(), ListEntry::Thread(i)));
            }
        }
    }
    entries
}

/// Threads naming you + problems: the header badge count.
pub fn attention_count(review: &ReviewState) -> usize {
    let me = review.me.as_str();
    review.invalid.len() + review.threads.iter().filter(|t| t.concerns(me)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::review::{test_thread, Invalid, ReviewState};

    #[test]
    fn entries_group_by_assignee_yours_first_unassigned_last() {
        let review = ReviewState {
            me: "mia".into(),
            // scanner order: priority first
            threads: vec![
                test_thread("CR", "amy", None),
                test_thread("CR", "amy", Some("zara")),
                test_thread("CR", "amy", Some("mia")),
                // Addressed: back to alice, whoever it was for.
                test_thread("XCR", "alice", Some("zara")),
                test_thread("CR-someday", "amy", Some("mia")),
            ],
            invalid: vec![Invalid {
                problem: "p".into(),
                text: "stray".into(),
                file: "f.rs".into(),
                line: 9,
                last_line: 9,
            }],
        };
        let labels = |r: &ReviewState| -> Vec<String> {
            group_entries(r).into_iter().map(|(s, _)| s).collect()
        };
        assert_eq!(
            labels(&review),
            [
                "Problems",
                "mia (you)",
                "mia (you)",
                "alice",
                "zara",
                "Unassigned"
            ]
        );

        // No identity: no (you) group, everyone alphabetical.
        let anon = ReviewState {
            me: String::new(),
            ..review
        };
        assert_eq!(
            labels(&anon),
            ["Problems", "alice", "mia", "mia", "zara", "Unassigned"]
        );
    }
}
