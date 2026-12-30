//! The read-only code-context data: a file's lines with each discussion
//! collapsed to a marker row. Frontends render this however they like
//! (overlay in the TUI, modal in the web panel).

use std::path::Path;

use serde::Serialize;

use crate::core::review::ReviewState;

/// One display row of the code-context view.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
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

/// File lines -> context rows, with each (start, end, active, label) range
/// of discussion comment lines collapsed to a single marker row. Line
/// numbers are real file numbers, so gaps show where discussions live.
/// Returns the rows and the index of the active marker.
pub fn build_context_rows(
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

/// Context rows for the file holding the discussion at `active_line`:
/// every thread in the file collapses to a marker; an invalid CR collapses
/// only when it *is* the active entry. Returns the rows and the
/// index of the active marker.
pub fn file_context(
    review: &ReviewState,
    root: &Path,
    file: &Path,
    active_line: usize,
) -> std::io::Result<(Vec<ContextRow>, usize)> {
    let content = std::fs::read_to_string(root.join(file))?;
    let lines: Vec<String> = content.lines().map(str::to_string).collect();
    let mut ranges: Vec<(usize, usize, bool, String)> = review
        .threads
        .iter()
        .filter(|t| t.file == file)
        .map(|t| {
            (
                t.line,
                t.last_line,
                t.line == active_line,
                format!("{} {}", t.label(), t.assignee().unwrap_or(&t.reporter)),
            )
        })
        .collect();
    if let Some(i) = review
        .invalid
        .iter()
        .find(|i| i.file == file && i.line == active_line)
    {
        ranges.push((i.line, i.last_line, true, "✗ invalid CR".to_string()));
    }
    ranges.sort_by_key(|r| r.0);
    Ok(build_context_rows(&lines, &ranges))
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
    fn context_rows_without_ranges_are_plain_code() {
        let (rows, _) = build_context_rows(&lines(3), &[]);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| matches!(r, ContextRow::Code { .. })));
    }
}
