use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::Context;
use regex::Regex;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Kind {
    #[serde(rename = "CR")]
    Cr,
    #[serde(rename = "CR-soon")]
    CrSoon,
    #[serde(rename = "CR-later")]
    CrLater,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Cr => "CR",
            Kind::CrSoon => "CR-soon",
            Kind::CrLater => "CR-later",
        }
    }

    fn precedence(self) -> u8 {
        match self {
            Kind::Cr => 0,
            Kind::CrSoon => 1,
            Kind::CrLater => 2,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Reply {
    pub user: String,
    pub text: String,
    /// `XCR <user> for <target>: ...` pings target — it pulls the whole
    /// thread into their "For you" group.
    pub mentions: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Thread {
    pub kind: Kind,
    /// Who must address this.
    pub assignee: String,
    /// Who wrote the CR. `CR gavin:` = gavin is both author and assignee;
    /// `CR gavin for claude:` = gavin wrote it, claude addresses it. The
    /// writer always names themselves — no blame inference needed.
    pub author: String,
    pub file: PathBuf, // repo-relative
    pub line: usize,   // 1-based line of the CR marker
    /// Last source line the thread occupies — replies are inserted after it.
    pub last_line: usize,
    /// Leading whitespace and comment leader of the CR line, reused verbatim
    /// when faz writes a reply so it matches the surrounding style.
    pub indent: String,
    pub leader: String,
    pub body: String,
    pub replies: Vec<Reply>,
}

impl Thread {
    /// Does this thread need `me`'s attention? Yes when my name is anywhere
    /// in its markers: assignee, author, or the target of an
    /// `XCR <who> for <me>:` mention.
    pub fn concerns(&self, me: &str) -> bool {
        self.assignee == me
            || self.author == me
            || self
                .replies
                .iter()
                .any(|r| r.mentions.as_deref() == Some(me))
    }
}

/// An XCR with a blank line or code before it — a bug per the CR convention.
#[derive(Clone, Debug, Serialize)]
pub struct Orphan {
    pub user: String,
    pub text: String,
    pub file: PathBuf,
    pub line: usize,
}

pub struct ReviewState {
    pub me: String,
    pub threads: Vec<Thread>,
    pub orphans: Vec<Orphan>,
}

/// A marker must sit right after a comment leader: strings and prose don't match.
/// `CR <author> for <assignee>: ...` — author raised it, assignee addresses it.
/// `CR <author>: ...` — the writer is both author and assignee.
fn marker_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(\s*)(//+|#+|--+|;+|\*+|/\*+|<!--|%+)\s*(XCR|CR-soon|CR-later|CR)\s+([A-Za-z0-9._-]+)(?:\s+for\s+([A-Za-z0-9._-]+))?\s*:\s*(.*)$",
        )
        .unwrap()
    })
}

/// (author, assignee) from a marker match: `CR a for b:` = (a, b);
/// `CR a:` = (a, a) — the writer self-assigns.
fn users_from(caps: &regex::Captures) -> (String, String) {
    let first = caps[4].to_lowercase();
    match caps.get(5) {
        Some(second) => (first, second.as_str().to_lowercase()),
        None => (first.clone(), first),
    }
}

fn comment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(//+|#+|--+|;+|\*+|/\*+|<!--|%+)(.*)$").unwrap())
}

fn clean(text: &str) -> String {
    text.trim()
        .trim_end_matches("*/")
        .trim_end_matches("-->")
        .trim()
        .to_string()
}

/// Which comment syntax a leader belongs to. Lines only continue a thread when
/// their leader matches the thread's — otherwise `*p = f();`, `#include`, or
/// `--i;` right under a `// CR` would be swallowed as continuation text.
fn leader_family(leader: &str) -> &'static str {
    if leader.starts_with("//") {
        "//"
    } else if leader.starts_with('#') {
        "#"
    } else if leader.starts_with("--") {
        "--"
    } else if leader.starts_with(';') {
        ";"
    } else if leader.starts_with("/*") {
        "/*"
    } else if leader.starts_with('*') {
        "*"
    } else if leader.starts_with('%') {
        "%"
    } else {
        "<!--"
    }
}

/// `/*`-opened blocks conventionally continue with bare `*` lines.
fn family_compatible(thread: &str, line: &str) -> bool {
    thread == line || (thread == "/*" && line == "*")
}

/// Closing token a written reply line needs to stay a valid comment.
fn closer_for(leader: &str) -> &'static str {
    match leader_family(leader) {
        "/*" => " */",
        "<!--" => " -->",
        _ => "",
    }
}

pub fn scan(root: &Path) -> ReviewState {
    let me = identity(root);
    let mut threads = Vec::new();
    let mut orphans = Vec::new();

    // .fazignore (gitignore syntax) excludes files from review scanning
    // without git-ignoring them — docs and demos that *mention* the CR
    // syntax would otherwise pollute the panel and `faz status`.
    let walker = ignore::WalkBuilder::new(root)
        .require_git(false)
        .add_custom_ignore_filename(".fazignore")
        .build();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(bytes) = fs::read(path) else { continue };
        if bytes.contains(&0) {
            continue; // binary
        }
        let text = String::from_utf8_lossy(&bytes);
        let rel = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        let (t, o) = parse_lines(&rel, &text);
        threads.extend(t);
        orphans.extend(o);
    }

    let mut state = ReviewState {
        me,
        threads,
        orphans,
    };
    sort_state(&mut state);
    state
}

/// Re-parse one file and splice its threads/orphans into the state. A
/// missing or unreadable file simply drops its entries (delete/rename).
pub fn rescan_file(state: &mut ReviewState, root: &Path, rel: &Path) {
    state.threads.retain(|t| t.file != rel);
    state.orphans.retain(|o| o.file != rel);
    if let Ok(bytes) = fs::read(root.join(rel)) {
        if !bytes.contains(&0) {
            let text = String::from_utf8_lossy(&bytes);
            let (threads, orphans) = parse_lines(rel, &text);
            state.threads.extend(threads);
            state.orphans.extend(orphans);
        }
    }
    sort_state(state);
}

fn sort_state(state: &mut ReviewState) {
    state.threads.sort_by(|a, b| {
        (a.kind.precedence(), &a.file, a.line).cmp(&(b.kind.precedence(), &b.file, b.line))
    });
    state
        .orphans
        .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
}

fn parse_lines(file: &Path, text: &str) -> (Vec<Thread>, Vec<Orphan>) {
    struct Building {
        thread: Thread,
        last_line: usize,
        family: &'static str,
    }

    let mut threads = Vec::new();
    let mut orphans = Vec::new();
    let mut cur: Option<Building> = None;

    let flush = |cur: &mut Option<Building>, threads: &mut Vec<Thread>| {
        if let Some(mut b) = cur.take() {
            b.thread.last_line = b.last_line;
            // Blank continuations may leave trailing newlines.
            b.thread.body = b.thread.body.trim_end().to_string();
            for r in &mut b.thread.replies {
                r.text = r.text.trim_end().to_string();
            }
            threads.push(b.thread);
        }
    };

    for (idx, raw) in text.lines().enumerate() {
        let lineno = idx + 1;
        if let Some(c) = marker_re().captures(raw) {
            let family = leader_family(&c[2]);
            let user = c[4].to_lowercase();
            let txt = clean(&c[6]);
            if &c[3] == "XCR" {
                let mentions = c.get(5).map(|m| m.as_str().to_lowercase());
                match cur.as_mut() {
                    // Adjacent to an open thread, same comment syntax: a reply.
                    Some(b) if b.last_line + 1 == lineno && family_compatible(b.family, family) => {
                        b.thread.replies.push(Reply {
                            user,
                            text: txt,
                            mentions,
                        });
                        b.last_line = lineno;
                    }
                    // Space or code before an XCR is a bug in the code.
                    _ => {
                        flush(&mut cur, &mut threads);
                        orphans.push(Orphan {
                            user,
                            text: txt,
                            file: file.into(),
                            line: lineno,
                        });
                    }
                }
            } else {
                flush(&mut cur, &mut threads);
                let kind = match &c[3] {
                    "CR" => Kind::Cr,
                    "CR-soon" => Kind::CrSoon,
                    _ => Kind::CrLater,
                };
                let (author, assignee) = users_from(&c);
                cur = Some(Building {
                    thread: Thread {
                        kind,
                        assignee,
                        author,
                        file: file.into(),
                        line: lineno,
                        last_line: lineno,
                        indent: c[1].to_string(),
                        leader: c[2].to_string(),
                        body: txt,
                        replies: Vec::new(),
                    },
                    last_line: lineno,
                    family,
                });
            }
        } else if let Some(c) = comment_re().captures(raw) {
            // Plain comment line: continues the last entry while adjacent and
            // written in the same comment syntax. Line structure is preserved
            // (comment text is markdown); blank comment lines are paragraph
            // breaks.
            let family = leader_family(&c[1]);
            match cur.as_mut() {
                Some(b) if b.last_line + 1 == lineno && family_compatible(b.family, family) => {
                    let content = clean(&c[2]);
                    let target = match b.thread.replies.last_mut() {
                        Some(r) => &mut r.text,
                        None => &mut b.thread.body,
                    };
                    target.push('\n');
                    target.push_str(&content);
                    b.last_line = lineno;
                }
                _ => flush(&mut cur, &mut threads),
            }
        } else {
            // Code or blank: comment block over.
            flush(&mut cur, &mut threads);
        }
    }
    flush(&mut cur, &mut threads);

    (threads, orphans)
}

/// Insert an XCR reply after the thread's last line. Pure so it's testable;
/// `append_reply` wraps it with file I/O.
fn insert_reply_line(
    content: &str,
    thread: &Thread,
    me: &str,
    text: &str,
) -> anyhow::Result<String> {
    let lines: Vec<&str> = content.lines().collect();
    let marker = lines
        .get(thread.line - 1)
        .context("file is shorter than when it was scanned")?;

    // The CR must still be where the scan saw it — refuse to write into a
    // file that moved underneath us.
    validate_marker(marker, thread)?;
    anyhow::ensure!(
        thread.last_line <= lines.len(),
        "file is shorter than when it was scanned"
    );

    let text = text.trim();
    let closer = closer_for(&thread.leader);
    // Closer-style comments (/* */, <!-- -->) stay single-line: a closer per
    // continuation line would be noise. Line comments keep the draft's lines
    // as continuations, preserving markdown structure.
    let reply_lines: Vec<String> = if closer.is_empty() {
        let mut it = text.lines();
        let first = it.next().unwrap_or("");
        let mut ls = vec![
            format!("{}{} XCR {}: {}", thread.indent, thread.leader, me, first)
                .trim_end()
                .to_string(),
        ];
        for l in it {
            ls.push(
                format!("{}{}   {}", thread.indent, thread.leader, l)
                    .trim_end()
                    .to_string(),
            );
        }
        ls
    } else {
        vec![format!(
            "{}{} XCR {}: {}{}",
            thread.indent,
            thread.leader,
            me,
            text.replace(['\n', '\r'], " "),
            closer
        )]
    };
    // A continuation that itself parses as a marker would corrupt the thread.
    for l in reply_lines.iter().skip(1) {
        anyhow::ensure!(
            !marker_re().is_match(l),
            "a reply line may not start with a CR/XCR marker"
        );
    }

    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + reply_lines.len());
    out.extend(&lines[..thread.last_line]);
    out.extend(reply_lines.iter().map(String::as_str));
    out.extend(&lines[thread.last_line..]);
    let mut joined = out.join("\n");
    if content.ends_with('\n') {
        joined.push('\n');
    }
    Ok(joined)
}

fn validate_marker(marker_line: &str, thread: &Thread) -> anyhow::Result<()> {
    let caps = marker_re()
        .captures(marker_line)
        .context("the CR marker is no longer on its scanned line — rescan (R)")?;
    let (_, assignee) = users_from(&caps);
    anyhow::ensure!(
        &caps[3] == thread.kind.label() && assignee == thread.assignee,
        "a different CR now occupies this line — rescan (R)"
    );
    Ok(())
}

/// Delete a completed thread — the CR line, its continuations, and every
/// XCR — from the file content. Pure for testability.
fn remove_thread_lines(content: &str, thread: &Thread) -> anyhow::Result<String> {
    let lines: Vec<&str> = content.lines().collect();
    let marker = lines
        .get(thread.line - 1)
        .context("file is shorter than when it was scanned")?;
    validate_marker(marker, thread)?;
    anyhow::ensure!(
        thread.last_line <= lines.len(),
        "file is shorter than when it was scanned"
    );

    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    out.extend(&lines[..thread.line - 1]);
    out.extend(&lines[thread.last_line..]);
    let mut joined = out.join("\n");
    if content.ends_with('\n') && !joined.is_empty() {
        joined.push('\n');
    }
    Ok(joined)
}

/// Mark a thread complete: remove it from the source file entirely.
pub fn complete_thread(root: &Path, thread: &Thread) -> anyhow::Result<()> {
    let path = root.join(&thread.file);
    let content =
        fs::read_to_string(&path).with_context(|| format!("reading {}", thread.file.display()))?;
    let updated = remove_thread_lines(&content, thread)?;
    fs::write(&path, updated).with_context(|| format!("writing {}", thread.file.display()))
}

/// Write an XCR reply from `me` into the thread's source file.
pub fn append_reply(root: &Path, thread: &Thread, me: &str, text: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!text.trim().is_empty(), "empty reply");
    let path = root.join(&thread.file);
    let content =
        fs::read_to_string(&path).with_context(|| format!("reading {}", thread.file.display()))?;
    let updated = insert_reply_line(&content, thread, me, text)?;
    fs::write(&path, updated).with_context(|| format!("writing {}", thread.file.display()))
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

#[cfg(test)]
mod tests {
    use super::*;

    // Assemble markers so scanning faz's own source doesn't pick up fixtures.
    fn cr(rest: &str) -> String {
        format!("// {}{}", "C", rest)
    }

    fn parse(src: &str) -> (Vec<Thread>, Vec<Orphan>) {
        parse_lines(Path::new("test.rs"), src)
    }

    #[test]
    fn detects_cr_with_leader_only() {
        let src = format!(
            "{}\nlet s = \"{} alice: not a real one\";\n",
            cr("R alice: fix this"),
            "CR"
        );
        let (threads, orphans) = parse(&src);
        assert_eq!(threads.len(), 1);
        assert!(orphans.is_empty());
        assert_eq!(threads[0].assignee, "alice");
        assert_eq!(threads[0].body, "fix this");
        assert_eq!(threads[0].kind, Kind::Cr);
        assert_eq!(threads[0].line, 1);
    }

    #[test]
    fn threads_with_continuation_and_replies() {
        let src = [
            cr("R alice: is this bound right?"),
            "//   it fails on empty input".to_string(),
            format!("// X{} bob: yes, checked upstream", "CR"),
            "//   twice".to_string(),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert!(orphans.is_empty());
        assert_eq!(threads.len(), 1);
        // Line structure is preserved: comment text is markdown.
        assert_eq!(
            threads[0].body,
            "is this bound right?\nit fails on empty input"
        );
        assert_eq!(threads[0].replies.len(), 1);
        assert_eq!(threads[0].replies[0].user, "bob");
        assert_eq!(threads[0].replies[0].text, "yes, checked upstream\ntwice");
        assert_eq!(threads[0].last_line, 4);
    }

    #[test]
    fn xcr_after_blank_line_is_orphan() {
        let src = [
            cr("R alice: fix"),
            String::new(),
            format!("// X{} bob: too far away", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert_eq!(threads.len(), 1);
        assert!(threads[0].replies.is_empty());
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].user, "bob");
        assert_eq!(orphans[0].line, 3);
    }

    #[test]
    fn xcr_after_code_is_orphan() {
        let src = [
            cr("R alice: fix"),
            "let x = 1;".to_string(),
            format!("// X{} bob: detached", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert_eq!(threads.len(), 1);
        assert_eq!(orphans.len(), 1);
    }

    #[test]
    fn xcr_with_no_cr_is_orphan() {
        let src = format!("// X{} bob: reply to nothing", "CR");
        let (threads, orphans) = parse(&src);
        assert!(threads.is_empty());
        assert_eq!(orphans.len(), 1);
    }

    #[test]
    fn soon_and_later_kinds() {
        let src = [
            format!("# {}-soon carol: soonish", "CR"),
            String::new(),
            format!("-- {}-later dave: eventually", "CR"),
        ]
        .join("\n");
        let (threads, _) = parse(&src);
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].kind, Kind::CrSoon);
        assert_eq!(threads[1].kind, Kind::CrLater);
        assert_eq!(threads[1].assignee, "dave");
    }

    #[test]
    fn block_comment_leaders_and_suffix_stripping() {
        let src = format!("/* {} eve: inside block */", "CR");
        let (threads, _) = parse(&src);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].body, "inside block");
    }

    #[test]
    fn usernames_with_dots_and_dashes() {
        let src = cr("R gavin.leroy: dotted name");
        let (threads, _) = parse(&src);
        assert_eq!(threads[0].assignee, "gavin.leroy");
    }

    #[test]
    fn code_lines_starting_with_leader_tokens_are_not_continuations() {
        // *deref, #include, --decrement are code, not comments.
        for code in ["*handle = compute();", "#include <foo.h>", "--i;"] {
            let src = format!("{}\n{}\n", cr("R alice: check this"), code);
            let (threads, orphans) = parse(&src);
            assert!(orphans.is_empty());
            assert_eq!(threads.len(), 1, "code line: {code}");
            assert_eq!(threads[0].body, "check this", "code line absorbed: {code}");
        }
    }

    #[test]
    fn block_comment_star_continuation_still_threads() {
        let src = [
            format!("/* {} eve: block start", "CR"),
            " * with continuation".to_string(),
            format!(" * X{} bob: block reply */", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert!(orphans.is_empty());
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].body, "block start\nwith continuation");
        assert_eq!(threads[0].replies.len(), 1);
        assert_eq!(threads[0].replies[0].text, "block reply");
    }

    #[test]
    fn mismatched_leader_xcr_is_orphan() {
        let src = [
            cr("R alice: c-style"),
            format!("# X{} bob: python-style", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert_eq!(threads.len(), 1);
        assert!(threads[0].replies.is_empty());
        assert_eq!(orphans.len(), 1);
    }

    #[test]
    fn blank_comment_line_keeps_thread_open() {
        let src = [
            cr("R alice: fix"),
            "//".to_string(),
            format!("// X{} bob: still attached", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse(&src);
        assert!(orphans.is_empty());
        assert_eq!(threads[0].replies.len(), 1);
    }

    #[test]
    fn insert_reply_after_thread() {
        let src = format!(
            "fn f() {{}}\n{}\n//   more detail\nfn g() {{}}\n",
            cr("R alice: fix this")
        );
        let (threads, _) = parse(&src);
        let updated = insert_reply_line(&src, &threads[0], "gavinleroy", "on it").unwrap();
        let expected_line = format!("// X{} gavinleroy: on it", "CR");
        let lines: Vec<&str> = updated.lines().collect();
        assert_eq!(lines[3], expected_line); // after the continuation line
        assert_eq!(lines[4], "fn g() {}");
        // Round-trip: the written reply parses back into the thread.
        let (rethreads, reorphans) = parse(&updated);
        assert!(reorphans.is_empty());
        assert_eq!(rethreads[0].replies.len(), 1);
        assert_eq!(rethreads[0].replies[0].user, "gavinleroy");
    }

    #[test]
    fn insert_reply_preserves_indent_and_leader() {
        let src = format!("    # {}-soon carol: python thing\n", "CR");
        let (threads, _) = parse(&src);
        let updated = insert_reply_line(&src, &threads[0], "me", "ok").unwrap();
        assert!(updated
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("    # XCR me: ok"));
    }

    #[test]
    fn insert_reply_closes_block_and_html_comments() {
        for (open, want) in [
            (format!("/* {} eve: block */", "CR"), "/* XCR me: yes */"),
            (
                format!("<!-- {} eve: html -->", "CR"),
                "<!-- XCR me: yes -->",
            ),
        ] {
            let (threads, _) = parse(&open);
            let updated = insert_reply_line(&open, &threads[0], "me", "yes").unwrap();
            assert_eq!(updated.lines().nth(1).unwrap(), want);
            // Round-trip parses as a reply, not an orphan.
            let (rethreads, reorphans) = parse(&updated);
            assert!(reorphans.is_empty(), "orphan after reply to {open}");
            assert_eq!(rethreads[0].replies.len(), 1);
        }
    }

    #[test]
    fn insert_reply_refuses_moved_marker() {
        let src = format!("{}\n", cr("R alice: fix"));
        let (threads, _) = parse(&src);
        let moved = format!("fn pushed_down() {{}}\n{}\n", cr("R alice: fix"));
        assert!(insert_reply_line(&moved, &threads[0], "me", "hi").is_err());
    }

    #[test]
    fn xcr_mention_pulls_thread_into_concerns() {
        let src = [
            cr("R alice for bob: someone elses thread"),
            format!("// X{} gavinleroy for claude: what do you think?", "CR"),
        ]
        .join("\n");
        let (threads, _) = parse(&src);
        assert_eq!(threads[0].replies[0].user, "gavinleroy");
        assert_eq!(threads[0].replies[0].mentions.as_deref(), Some("claude"));
        // alice owns it, bob is assigned, claude was mentioned:
        assert!(threads[0].concerns("alice"));
        assert!(threads[0].concerns("bob"));
        assert!(threads[0].concerns("claude"));
        assert!(!threads[0].concerns("dave"));
    }

    #[test]
    fn plain_xcr_has_no_mention() {
        let src = [
            cr("R bob: thread"),
            format!("// X{} alice: plain reply", "CR"),
        ]
        .join("\n");
        let (threads, _) = parse(&src);
        assert_eq!(threads[0].replies[0].mentions, None);
        assert!(!threads[0].concerns("claude"));
    }

    #[test]
    fn owner_for_assignee_syntax() {
        let src = cr("R alice for bob: please review this");
        let (threads, _) = parse(&src);
        assert_eq!(threads[0].author, "alice");
        assert_eq!(threads[0].assignee, "bob");
        assert_eq!(threads[0].body, "please review this");
        // Single-name form: the writer is both author and assignee.
        let (threads, _) = parse(&cr("R bob: self-assigned"));
        assert_eq!(threads[0].author, "bob");
        assert_eq!(threads[0].assignee, "bob");
    }

    #[test]
    fn remove_thread_deletes_exactly_the_thread() {
        let src = format!(
            "fn before() {{}}\n{}\n//   continuation\n// X{} bob: a reply\nfn after() {{}}\n",
            cr("R alice for bob: kill me"),
            "CR"
        );
        let (threads, _) = parse(&src);
        let updated = remove_thread_lines(&src, &threads[0]).unwrap();
        assert_eq!(updated, "fn before() {}\nfn after() {}\n");
        // Round-trip: nothing left to parse.
        let (rethreads, reorphans) = parse(&updated);
        assert!(rethreads.is_empty() && reorphans.is_empty());
    }

    #[test]
    fn remove_thread_refuses_moved_marker() {
        let src = format!("{}\n", cr("R alice: fix"));
        let (threads, _) = parse(&src);
        let moved = format!("fn pushed() {{}}\n{}\n", cr("R alice: fix"));
        assert!(remove_thread_lines(&moved, &threads[0]).is_err());
    }

    #[test]
    fn reply_to_owner_for_assignee_thread() {
        let src = format!("{}\n", cr("R alice for bob: two-name"));
        let (threads, _) = parse(&src);
        let updated = insert_reply_line(&src, &threads[0], "bob", "done").unwrap();
        let (rethreads, reorphans) = parse(&updated);
        assert!(reorphans.is_empty());
        assert_eq!(rethreads[0].replies.len(), 1);
    }

    #[test]
    fn rescan_file_splices_and_drops() {
        let dir = std::env::temp_dir().join(format!("faz-rescan-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        fs::write(&file, format!("{}\n", cr("R alice: original"))).unwrap();
        let mut state = scan(&dir);
        assert_eq!(state.threads.len(), 1);
        assert_eq!(state.threads[0].body, "original");

        // Edit: thread text changes, an orphan appears.
        fs::write(
            &file,
            format!(
                "{}\nfn x() {{}}\n// X{} bob: stray\n",
                cr("R alice: edited"),
                "CR"
            ),
        )
        .unwrap();
        rescan_file(&mut state, &dir, Path::new("a.rs"));
        assert_eq!(state.threads.len(), 1);
        assert_eq!(state.threads[0].body, "edited");
        assert_eq!(state.orphans.len(), 1);

        // Delete: everything from that file drops.
        fs::remove_file(&file).unwrap();
        rescan_file(&mut state, &dir, Path::new("a.rs"));
        assert!(state.threads.is_empty() && state.orphans.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fazignore_excludes_files_from_scanning() {
        let dir = std::env::temp_dir().join(format!("faz-ignore-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("real.rs"),
            format!("{}\n", cr("R alice: real item")),
        )
        .unwrap();
        fs::write(
            dir.join("DOCS.md"),
            format!("{}\n", cr("R bob: just an example")),
        )
        .unwrap();
        fs::write(dir.join(".fazignore"), "DOCS.md\n").unwrap();
        let state = scan(&dir);
        assert_eq!(state.threads.len(), 1);
        assert_eq!(state.threads[0].assignee, "alice");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn latex_comments_are_first_class() {
        // % is the LaTeX comment leader — a primary use case (paper review).
        let src = [
            format!("% {} alice for bob: tighten the bound in Theorem 3", "CR"),
            "%   the constant looks loose by a factor of 2".to_string(),
            format!("% X{} bob: fixed — see the new Lemma 3.1", "CR"),
            "\\begin{theorem}".to_string(),
        ]
        .join("\n");
        let (threads, orphans) = parse_lines(Path::new("paper.tex"), &src);
        assert!(orphans.is_empty());
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].author, "alice");
        assert_eq!(threads[0].assignee, "bob");
        assert_eq!(
            threads[0].body,
            "tighten the bound in Theorem 3\nthe constant looks loose by a factor of 2"
        );
        assert_eq!(threads[0].replies[0].text, "fixed — see the new Lemma 3.1");

        // Replies written by faz reuse the % leader and round-trip.
        let updated =
            insert_reply_line(&src, &threads[0], "carol", "verified numerically").unwrap();
        assert_eq!(
            updated.lines().nth(3).unwrap(),
            format!("% X{} carol: verified numerically", "CR")
        );
        let (rethreads, reorphans) = parse_lines(Path::new("paper.tex"), &updated);
        assert!(reorphans.is_empty());
        assert_eq!(rethreads[0].replies.len(), 2);
    }

    #[test]
    fn repeated_leaders_detect_and_write_back_verbatim() {
        // %% (common LaTeX convention), /// (doc comments), ## etc. — every
        // leader is +-quantified, and mixed counts within a family thread.
        let src = [
            format!("%% {} alice for bob: double-percent marker", "CR"),
            "%%% deeper continuation".to_string(),
            format!("% X{} bob: single-percent reply, same family", "CR"),
        ]
        .join("\n");
        let (threads, orphans) = parse_lines(Path::new("p.tex"), &src);
        assert!(orphans.is_empty());
        assert_eq!(threads.len(), 1);
        assert_eq!(
            threads[0].body,
            "double-percent marker\ndeeper continuation"
        );
        assert_eq!(threads[0].replies.len(), 1);
        assert_eq!(threads[0].leader, "%%");
        // faz-written replies reuse the thread's exact leader.
        let updated = insert_reply_line(&src, &threads[0], "carol", "ok").unwrap();
        assert_eq!(
            updated.lines().nth(3).unwrap(),
            format!("%% X{} carol: ok", "CR")
        );

        let (t3, _) = parse_lines(
            Path::new("d.rs"),
            &format!("/// {} dave: doc-comment marker", "CR"),
        );
        assert_eq!(t3[0].leader, "///");
    }

    #[test]
    fn percent_is_its_own_comment_family() {
        // A % line under a // thread is not a continuation.
        let src = [
            cr("R alice: c-style thread"),
            "% stray latex-style line".to_string(),
        ]
        .join("\n");
        let (threads, _) = parse_lines(Path::new("t.rs"), &src);
        assert_eq!(threads[0].body, "c-style thread");
        assert_eq!(threads[0].last_line, 1);
    }

    #[test]
    fn gh_hosts_user_parsing() {
        let yml = "github.com:\n    git_protocol: https\n    users:\n        gavinleroy:\n            oauth_token: gho_xxx\n    user: gavinleroy\n";
        assert_eq!(parse_gh_hosts(yml).as_deref(), Some("gavinleroy"));
        assert_eq!(parse_gh_hosts(""), None);
        assert_eq!(parse_gh_hosts("github.com:\n  user:\n"), None);
    }

    #[test]
    fn multiline_reply_writes_continuations() {
        let src = format!("{}\nfn after() {{}}\n", cr("R alice: fix"));
        let (threads, _) = parse(&src);
        let updated =
            insert_reply_line(&src, &threads[0], "me", "first line\n- a list\n- of items").unwrap();
        let lines: Vec<&str> = updated.lines().collect();
        assert_eq!(lines[1], format!("// X{} me: first line", "CR"));
        assert_eq!(lines[2], "//   - a list");
        assert_eq!(lines[3], "//   - of items");
        assert_eq!(lines[4], "fn after() {}");
        // Round-trip: line structure survives.
        let (rethreads, reorphans) = parse(&updated);
        assert!(reorphans.is_empty());
        assert_eq!(
            rethreads[0].replies[0].text,
            "first line\n- a list\n- of items"
        );
    }

    #[test]
    fn multiline_reply_rejects_marker_lines() {
        let src = format!("{}\n", cr("R alice: fix"));
        let (threads, _) = parse(&src);
        let sneaky = format!("ok\n{} bob: injected", "CR");
        assert!(insert_reply_line(&src, &threads[0], "me", &sneaky).is_err());
    }

    #[test]
    fn block_comment_reply_stays_single_line() {
        let open = format!("/* {} eve: block */", "CR");
        let (threads, _) = parse(&open);
        let updated = insert_reply_line(&open, &threads[0], "me", "one\ntwo").unwrap();
        assert_eq!(updated.lines().nth(1).unwrap(), "/* XCR me: one two */");
    }
}
