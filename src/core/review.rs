//! Review state: which CRs the project holds and what they mean for you.
//!
//! The CR language itself belongs to crs — see `core::crs`, the only place
//! that parses or edits comments. This module decides which files to look at
//! and derives who must act, following crs's rules:
//!
//! - `CR a: ...` was reported by a and is assigned to nobody in particular;
//! - `CR a for b: ...` is b's to address;
//! - `XCR a for b: ...` has been addressed and is a's again, to remove or to
//!   turn back into a CR. An XCR is a *state* of the comment, not a reply:
//!   the discussion continues as paragraphs inside the same comment.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::core::crs;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Cr,
    Xcr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Qualifier {
    Soon,
    Someday,
}

/// When a CR is meant to be worked on (crs's `Priority`). An XCR is always
/// due now, whatever its qualifier: its reporter has something to look at.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Now,
    Soon,
    Someday,
}

/// One paragraph group of a discussion, attributed to whoever wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub user: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Thread {
    pub status: Status,
    pub qualifier: Option<Qualifier>,
    /// Who wrote the CR.
    pub reporter: String,
    /// Who the reporter asked to address it, if anyone.
    pub recipient: Option<String>,
    pub file: PathBuf, // repo-relative
    pub line: usize,   // 1-based first line of the comment
    pub last_line: usize,
    /// crs's digest of the text. With `line`, it names this CR in an edit, so
    /// a comment that changed since the scan is never overwritten.
    pub digest: String,
    /// The whole discussion, comment syntax removed (markdown).
    pub body: String,
}

impl Thread {
    /// The marker as written: `CR`, `CR-soon`, `XCR`, ...
    pub fn label(&self) -> &'static str {
        match (self.status, self.qualifier) {
            (Status::Cr, None) => "CR",
            (Status::Cr, Some(Qualifier::Soon)) => "CR-soon",
            (Status::Cr, Some(Qualifier::Someday)) => "CR-someday",
            (Status::Xcr, None) => "XCR",
            (Status::Xcr, Some(Qualifier::Soon)) => "XCR-soon",
            (Status::Xcr, Some(Qualifier::Someday)) => "XCR-someday",
        }
    }

    pub fn priority(&self) -> Priority {
        match (self.status, self.qualifier) {
            (Status::Xcr, _) | (Status::Cr, None) => Priority::Now,
            (Status::Cr, Some(Qualifier::Soon)) => Priority::Soon,
            (Status::Cr, Some(Qualifier::Someday)) => Priority::Someday,
        }
    }

    /// Whose move it is. None: the CR names nobody.
    pub fn assignee(&self) -> Option<&str> {
        match self.status {
            Status::Xcr => Some(&self.reporter),
            Status::Cr => self.recipient.as_deref(),
        }
    }

    /// Is `me` named in the header?
    pub fn concerns(&self, me: &str) -> bool {
        !me.is_empty() && (self.reporter == me || self.recipient.as_deref() == Some(me))
    }

    /// Only the two people in the header may remove a discussion.
    pub fn can_complete(&self, me: &str) -> bool {
        self.concerns(me)
    }

    pub fn complete_refusal(&self) -> String {
        match &self.recipient {
            Some(r) if *r != self.reporter => {
                format!("only {} or {r} can complete this CR", self.reporter)
            }
            _ => format!("only {} can complete this CR", self.reporter),
        }
    }

    /// The body split into who said what, for chat rendering. crs leaves the
    /// text free-form, with answers written as `bob: ...` paragraphs; a
    /// paragraph opens a message only when it starts with a user in `known`,
    /// so prose like `Note: ...` stays part of the message it is in.
    pub fn messages(&self, known: &BTreeSet<&str>) -> Vec<Message> {
        let mut out = Vec::new();
        let mut user = self.reporter.clone();
        let mut lines: Vec<&str> = Vec::new();
        let mut paragraph_start = false;
        for line in self.body.lines() {
            let opener = line.split_once(':').and_then(|(name, rest)| {
                let name = name.trim().to_lowercase();
                (paragraph_start && known.contains(name.as_str())).then_some((name, rest))
            });
            if let Some((name, rest)) = opener {
                out.push(Message {
                    user: std::mem::replace(&mut user, name),
                    text: dedent(&lines),
                });
                lines = vec![rest.trim_start()];
            } else {
                lines.push(line);
            }
            paragraph_start = line.trim().is_empty();
        }
        out.push(Message {
            user,
            text: dedent(&lines),
        });
        out
    }
}

/// Drop the indentation shared by every line after the first (which starts
/// right after the header or name).
fn dedent(lines: &[&str]) -> String {
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let shared = lines
        .iter()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| indent(l))
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(line.get(shared..).unwrap_or(""));
        } else {
            out.push_str(line);
        }
    }
    out.trim().to_string()
}

/// A comment crs recognizes as an attempted CR but can't make sense of.
#[derive(Clone, Debug)]
pub struct Invalid {
    pub problem: String,
    pub text: String,
    pub file: PathBuf,
    pub line: usize,
    pub last_line: usize,
}

#[derive(Debug, Default)]
pub struct ReviewState {
    pub me: String,
    pub threads: Vec<Thread>,
    pub invalid: Vec<Invalid>,
}

impl ReviewState {
    /// Everyone named in a CR header, plus you.
    pub fn known_users(&self) -> BTreeSet<&str> {
        self.threads
            .iter()
            .flat_map(|t| [Some(t.reporter.as_str()), t.recipient.as_deref()])
            .flatten()
            .chain([self.me.as_str()])
            .filter(|u| !u.is_empty())
            .collect()
    }

    fn extend(&mut self, found: crs::Found) {
        self.threads.extend(found.threads);
        self.invalid.extend(found.invalid);
        self.threads
            .sort_by(|a, b| (a.priority(), &a.file, a.line).cmp(&(b.priority(), &b.file, b.line)));
        self.invalid
            .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    }
}

/// Files that exclude paths from scanning without git-ignoring them — docs
/// and demos that *mention* the syntax. `.crs-ignore` is crs's own.
pub const IGNORE_FILES: [&str; 2] = [".fazignore", ".crs-ignore"];

pub fn scan(root: &Path) -> anyhow::Result<ReviewState> {
    let mut state = ReviewState {
        me: identity(root),
        ..ReviewState::default()
    };
    // crs's own search only sees files git already tracks; walking here keeps
    // CRs in brand-new files visible.
    let mut walker = ignore::WalkBuilder::new(root);
    walker.require_git(false);
    for name in IGNORE_FILES {
        walker.add_custom_ignore_filename(name);
    }
    let files: Vec<PathBuf> = walker
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| Some(e.path().strip_prefix(root).ok()?.to_path_buf()))
        .collect();
    state.extend(parse_files(root, &files)?);
    Ok(state)
}

/// Re-parse some files and splice the result into the state. A missing or
/// unreadable file simply drops its entries (delete/rename).
pub fn rescan_files(state: &mut ReviewState, root: &Path, files: &[PathBuf]) -> anyhow::Result<()> {
    let found = parse_files(root, files)?;
    state.threads.retain(|t| !files.contains(&t.file));
    state.invalid.retain(|i| !files.contains(&i.file));
    state.extend(found);
    Ok(())
}

fn parse_files(root: &Path, files: &[PathBuf]) -> anyhow::Result<crs::Found> {
    // Only an over-approximation, to avoid handing crs the whole tree.
    let candidates: Vec<&Path> = files
        .iter()
        .filter(|rel| {
            fs::read(root.join(rel)).is_ok_and(|bytes| {
                bytes.windows(2).any(|w| w == b"CR") && !bytes.contains(&0) // binary
            })
        })
        .map(PathBuf::as_path)
        .collect();
    crs::parse(root, &candidates)
}

/// Mark a thread complete: remove the comment from the source file.
pub fn complete_thread(root: &Path, thread: &Thread) -> anyhow::Result<()> {
    crs::edit(root, thread, crs::Edit::Remove)
}

/// Add a paragraph signed by `me` to the comment.
pub fn append_reply(root: &Path, thread: &Thread, me: &str, text: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!text.trim().is_empty(), "empty reply");
    crs::edit(root, thread, crs::Edit::Reply { user: me, text })
}

/// Turning a CR into an XCR hands the comment back to its reporter; the
/// other way around reopens it.
pub fn toggle_status(root: &Path, thread: &Thread) -> anyhow::Result<Status> {
    let status = match thread.status {
        Status::Cr => Status::Xcr,
        Status::Xcr => Status::Cr,
    };
    crs::edit(root, thread, crs::Edit::SetStatus(status))?;
    Ok(status)
}

/// Identity must be deliberate: FAZ_USER or a git configuration. `$USER` is
/// not accepted — an OS login name silently mismatching your CR handle is
/// worse than no identity at all. Returns the name and where it came from.
pub fn identity_source(root: &Path) -> Option<(String, &'static str)> {
    if let Ok(user) = std::env::var("FAZ_USER") {
        if !user.trim().is_empty() {
            return Some((normalize(&user), "FAZ_USER"));
        }
    }
    if let Some(user) = git_config(root, "github.user") {
        return Some((normalize(&user), "git config github.user"));
    }
    if let Some(user) = gh_cli_user() {
        return Some((normalize(&user), "gh CLI login"));
    }
    if let Some(name) = git_config(root, "user.name") {
        return Some((normalize(&name), "git config user.name"));
    }
    None
}

/// Empty string when no identity is configured: faz still renders every
/// discussion, but nothing is "yours" and writing actions are refused.
pub fn identity(root: &Path) -> String {
    identity_source(root)
        .map(|(user, _)| user)
        .unwrap_or_default()
}

fn git_config(root: &Path, key: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// The logged-in account of the GitHub CLI, read from its hosts.yml — no
/// network, no gh invocation.
fn gh_cli_user() -> Option<String> {
    let dir = std::env::var_os("GH_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".config/gh")))?;
    let text = fs::read_to_string(dir.join("hosts.yml")).ok()?;
    parse_gh_hosts(&text)
}

fn parse_gh_hosts(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("user:"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn normalize(name: &str) -> String {
    name.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// For tests across the crate: a one-line thread at `f.rs:1`.
#[cfg(test)]
pub fn test_thread(label: &str, reporter: &str, recipient: Option<&str>) -> Thread {
    let (status, rest) = match label.strip_prefix('X') {
        Some(rest) => (Status::Xcr, rest),
        None => (Status::Cr, label),
    };
    Thread {
        status,
        qualifier: match rest {
            "CR-soon" => Some(Qualifier::Soon),
            "CR-someday" => Some(Qualifier::Someday),
            _ => None,
        },
        reporter: reporter.into(),
        recipient: recipient.map(Into::into),
        file: PathBuf::from("f.rs"),
        line: 1,
        last_line: 1,
        digest: "d".into(),
        body: "x".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch project, removed on drop. Fixtures spell the marker `$CR` so
    /// scanning faz's own source doesn't pick them up.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("faz-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let project = Self(dir);
            for (file, text) in files {
                project.write(file, text);
            }
            project
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.0.join(file), src(text)).unwrap();
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.0.join(file)).unwrap()
        }

        fn scan(&self) -> ReviewState {
            scan(&self.0).unwrap()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn src(text: &str) -> String {
        text.replace("$CR", "CR").replace("$XCR", "XCR")
    }

    fn said(user: &str, text: &str) -> Message {
        Message {
            user: user.into(),
            text: text.into(),
        }
    }

    #[test]
    fn headers_follow_crs() {
        let p = Project::new(
            "headers",
            &[(
                "a.rs",
                "// $CR alice: anyone\n\n// $CR alice for Bob: bob's\n\n\
                 // $XCR alice for bob: back to alice\n\n// $CR-soon carol: soon\n\n\
                 // $CR-someday dave: one day\nlet s = \"$CR eve: a string\";\n",
            )],
        );
        let state = p.scan();
        assert!(state.invalid.is_empty());
        let got: Vec<_> = state
            .threads
            .iter()
            .map(|t| (t.line, t.label(), t.reporter.as_str(), t.assignee()))
            .collect();
        assert_eq!(
            got,
            [
                (1, "CR", "alice", None),
                (3, "CR", "alice", Some("bob")),
                (5, "XCR", "alice", Some("alice")),
                (7, "CR-soon", "carol", None),
                (9, "CR-someday", "dave", None),
            ]
        );
    }

    #[test]
    fn every_comment_syntax_is_found() {
        for (file, text) in [
            ("a.rs", "// $CR a for b: hi\n"),
            ("a.py", "# $CR a for b: hi\n"),
            ("a.sql", "-- $CR a for b: hi\n"),
            ("a.el", ";; $CR a for b: hi\n"),
            ("a.c", "/* $CR a for b: hi */\n"),
            ("a.ml", "(* $CR a for b: hi *)\n"),
            ("a.html", "<!-- $CR a for b: hi -->\n"),
            ("a.tex", "%% $CR a for b: hi\n"),
            ("b.rs", "let x = 1; // $CR a for b: hi\n"),
        ] {
            let p = Project::new(&format!("syntax-{file}"), &[(file, text)]);
            let state = p.scan();
            assert_eq!(state.threads.len(), 1, "{file}");
            assert_eq!(state.threads[0].body, "hi", "{file}");

            // A reply and a status change must read back; removal is clean.
            append_reply(&p.0, &state.threads[0], "b", "done\n- really").unwrap();
            let state = p.scan();
            assert_eq!(state.threads.len(), 1, "{file}: {}", p.read(file));
            assert_eq!(
                state.threads[0].messages(&state.known_users()),
                [said("a", "hi"), said("b", "done\n- really")],
                "{file}: {}",
                p.read(file)
            );
            assert_eq!(toggle_status(&p.0, &state.threads[0]).unwrap(), Status::Xcr);
            let state = p.scan();
            assert_eq!(state.threads[0].label(), "XCR", "{file}");
            complete_thread(&p.0, &state.threads[0]).unwrap();
            let left = if file == "b.rs" { "let x = 1;\n" } else { "" };
            assert_eq!(p.read(file), left, "{file}");
        }
    }

    #[test]
    fn latex_keeps_its_own_characters() {
        // `%` comments reach crs with `%` and `#` exchanged; neither the text
        // nor the file may show it.
        let p = Project::new(
            "latex",
            &[(
                "p.tex",
                "50\\% \\#1\n% $CR alice for bob: Theorem #3 is off by 5\\%\n\
                 %   second line\n\\begin{theorem}\n",
            )],
        );
        let state = p.scan();
        assert_eq!(state.threads.len(), 1);
        assert_eq!(
            state.threads[0].body,
            "Theorem #3 is off by 5\\%\nsecond line"
        );
        append_reply(&p.0, &state.threads[0], "bob", "100% fixed, see #4").unwrap();
        assert_eq!(
            p.read("p.tex"),
            src(
                "50\\% \\#1\n% $CR alice for bob: Theorem #3 is off by 5\\%\n\
                 %   second line\n%\n% bob: 100% fixed, see #4\n\\begin{theorem}\n"
            )
        );
    }

    #[test]
    fn unparseable_crs_are_reported() {
        let p = Project::new(
            "invalid",
            &[(
                "a.rs",
                "// $CR-later alice: old tier\n\n// $CR: nobody\n\n// $CR alice: fine\n",
            )],
        );
        let state = p.scan();
        assert_eq!(state.threads.len(), 1);
        assert_eq!(state.invalid.len(), 2);
        assert!(state.invalid[0].problem.contains("CR-someday"));
        assert_eq!(state.invalid[1].line, 3);
    }

    #[test]
    fn adjacent_crs_stay_separate() {
        // What faz used to write as a reply is, to crs, a second comment.
        let p = Project::new(
            "adjacent",
            &[(
                "a.rs",
                "// $CR alice for bob: first\n//   more\n// $XCR bob: second\nfn f() {}\n",
            )],
        );
        let state = p.scan();
        let lines: Vec<_> = state
            .threads
            .iter()
            .map(|t| (t.line, t.last_line))
            .collect();
        assert_eq!(lines, [(1, 2), (3, 3)]);
        assert_eq!(state.threads[0].body, "first\nmore");
        complete_thread(&p.0, &state.threads[0]).unwrap();
        assert_eq!(p.read("a.rs"), src("// $XCR bob: second\nfn f() {}\n"));
    }

    #[test]
    fn replies_that_would_break_the_comment_are_refused() {
        for (file, text, reply) in [
            ("a.c", "/* $CR a: x */\n", "see */ here"),
            ("a.rs", "// $CR a: x\n", "ok\n$CR b: injected"),
        ] {
            let p = Project::new(&format!("refuse-{file}"), &[(file, text)]);
            let thread = &p.scan().threads[0];
            assert!(append_reply(&p.0, thread, "me", &src(reply)).is_err());
            assert_eq!(p.read(file), src(text));
        }
    }

    #[test]
    fn edits_refuse_a_file_that_moved() {
        let p = Project::new("moved", &[("a.rs", "// $CR a: x\n")]);
        let state = p.scan();
        for moved in ["fn f() {}\n// $CR a: x\n", "// $CR a: y\n", ""] {
            p.write("a.rs", moved);
            assert!(append_reply(&p.0, &state.threads[0], "me", "hi").is_err());
            assert!(toggle_status(&p.0, &state.threads[0]).is_err());
            assert!(complete_thread(&p.0, &state.threads[0]).is_err());
            assert_eq!(p.read("a.rs"), src(moved));
        }
    }

    #[test]
    fn crlf_and_non_utf8_files_survive_edits() {
        let p = Project::new("bytes", &[]);
        let path = p.0.join("a.c");
        let mut bytes = src("// $CR a: x\r\nint caf").into_bytes();
        bytes.extend([0xe9, b'\r', b'\n']);
        fs::write(&path, &bytes).unwrap();
        append_reply(&p.0, &p.scan().threads[0], "b", "ok").unwrap();
        let mut want = src("// $CR a: x\r\n//\r\n// b: ok\r\nint caf").into_bytes();
        want.extend([0xe9, b'\r', b'\n']);
        assert_eq!(fs::read(&path).unwrap(), want);
    }

    #[test]
    fn only_known_users_open_a_message() {
        let mut t = test_thread("CR", "alice", Some("bob"));
        t.body = "first\n\nNote: still alice\n\nBob: done\n  - a\n    - b\nalice: not a paragraph"
            .into();
        let state = ReviewState {
            threads: vec![t],
            ..ReviewState::default()
        };
        assert_eq!(
            state.threads[0].messages(&state.known_users()),
            [
                said("alice", "first\n\nNote: still alice"),
                said("bob", "done\n  - a\n    - b\nalice: not a paragraph"),
            ]
        );
    }

    #[test]
    fn rescan_splices_and_drops() {
        let p = Project::new(
            "rescan",
            &[("a.rs", "// $CR a: one\n"), ("b.rs", "// $CR a: b\n")],
        );
        let mut state = p.scan();
        p.write("a.rs", "// $CR a: two\n\n// $CR: broken\n");
        rescan_files(&mut state, &p.0, &["a.rs".into()]).unwrap();
        assert_eq!(state.threads.len(), 2);
        assert_eq!(state.threads[0].body, "two");
        assert_eq!(state.invalid.len(), 1);

        fs::remove_file(p.0.join("a.rs")).unwrap();
        rescan_files(&mut state, &p.0, &["a.rs".into()]).unwrap();
        assert_eq!(state.threads.len(), 1);
        assert!(state.invalid.is_empty());
    }

    #[test]
    fn ignore_files_exclude_from_scanning() {
        let p = Project::new(
            "ignore",
            &[
                ("real.rs", "// $CR a: real\n"),
                ("DOCS.md", "// $CR b: example\n"),
                ("MORE.md", "// $CR c: example\n"),
                (".fazignore", "DOCS.md\n"),
                (".crs-ignore", "MORE.md\n"),
            ],
        );
        let state = p.scan();
        assert_eq!(state.threads.len(), 1);
        assert_eq!(state.threads[0].reporter, "a");
    }

    #[test]
    fn gh_hosts_user_parsing() {
        let yml = "github.com:\n    git_protocol: https\n    users:\n        gavinleroy:\n            oauth_token: gho_xxx\n    user: gavinleroy\n";
        assert_eq!(parse_gh_hosts(yml).as_deref(), Some("gavinleroy"));
        assert_eq!(parse_gh_hosts(""), None);
        assert_eq!(parse_gh_hosts("github.com:\n  user:\n"), None);
    }
}
