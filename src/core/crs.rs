//! The CR language, by way of crs (https://github.com/mbarbin/crs).
//!
//! crs is an OCaml library, so faz talks to a small bridge executable linked
//! against it (`crs-bridge/`). Every question about what a comment means and
//! every edit to one goes through here; no CR grammar lives in Rust.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::Context;
use serde::Deserialize;

use crate::core::review::{Invalid, Qualifier, Status, Thread};

#[derive(Default)]
pub struct Found {
    pub threads: Vec<Thread>,
    pub invalid: Vec<Invalid>,
}

pub enum Edit<'a> {
    Reply { user: &'a str, text: &'a str },
    SetStatus(Status),
    Remove,
}

#[derive(Deserialize)]
struct Comment {
    file: PathBuf,
    line: usize,
    last_line: usize,
    digest: String,
    body: String,
    #[serde(flatten)]
    header: Header,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Header {
    Valid {
        status: String,
        qualifier: Option<String>,
        reporter: String,
        recipient: Option<String>,
    },
    Invalid {
        problem: String,
    },
}

/// `FAZ_CRS` overrides the path the Nix build bakes in; a plain `cargo build`
/// has neither and looks on PATH, where the dev shell puts it.
fn bridge() -> Command {
    Command::new(
        std::env::var_os("FAZ_CRS")
            .or_else(|| option_env!("FAZ_CRS_BUILTIN").map(Into::into))
            .unwrap_or_else(|| "faz-crs".into()),
    )
}

fn checked(out: Output) -> anyhow::Result<Vec<u8>> {
    if out.status.success() {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    match stderr.trim() {
        "" => anyhow::bail!("faz-crs failed ({})", out.status),
        msg => anyhow::bail!("{msg}"),
    }
}

const MISSING: &str = "cannot run faz-crs, faz's bridge to crs (use the Nix build or dev shell)";

/// Every CR in `files` (relative to `root`). Fails as a whole rather than
/// skipping a file: `faz status` must never pass because parsing didn't happen.
pub fn parse(root: &Path, files: &[&Path]) -> anyhow::Result<Found> {
    let mut found = Found::default();
    if files.is_empty() {
        return Ok(found);
    }
    let mut child = bridge()
        .arg("parse")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(MISSING)?;
    // The bridge reads its whole input before printing, so this can't deadlock.
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let sent = files.iter().try_for_each(|file| {
        stdin.write_all(file.as_os_str().as_encoded_bytes())?;
        stdin.write_all(&[0])
    });
    drop(stdin);
    let out = checked(child.wait_with_output()?)?;
    sent.context("sending the file list to faz-crs")?;

    // Comment text comes from arbitrary files and needn't be UTF-8.
    let comments: Vec<Comment> = serde_json::from_str(&String::from_utf8_lossy(&out))
        .context("unexpected output from faz-crs")?;
    for c in comments {
        match c.header {
            Header::Valid {
                status,
                qualifier,
                reporter,
                recipient,
            } => found.threads.push(Thread {
                status: if status == "XCR" {
                    Status::Xcr
                } else {
                    Status::Cr
                },
                qualifier: match qualifier.as_deref() {
                    None => None,
                    Some("soon") => Some(Qualifier::Soon),
                    Some(_) => Some(Qualifier::Someday),
                },
                reporter: reporter.to_lowercase(),
                recipient: recipient.map(|r| r.to_lowercase()),
                file: c.file,
                line: c.line,
                last_line: c.last_line,
                digest: c.digest,
                body: c.body,
            }),
            Header::Invalid { problem } => found.invalid.push(Invalid {
                problem,
                text: c.body,
                file: c.file,
                line: c.line,
                last_line: c.last_line,
            }),
        }
    }
    Ok(found)
}

/// Apply one edit to the thread's file. The bridge checks that the comment is
/// still where the scan saw it and returns the new contents.
pub fn edit(root: &Path, thread: &Thread, edit: Edit) -> anyhow::Result<()> {
    let path = root.join(&thread.file);
    let name = match edit {
        Edit::Reply { .. } => "reply",
        Edit::SetStatus(_) => "status",
        Edit::Remove => "remove",
    };
    let mut cmd = bridge();
    cmd.arg(name)
        .arg(&path)
        .arg(thread.line.to_string())
        .arg(&thread.digest);
    match edit {
        Edit::Reply { user, text } => cmd.args([user, text]),
        Edit::SetStatus(Status::Cr) => cmd.arg("CR"),
        Edit::SetStatus(Status::Xcr) => cmd.arg("XCR"),
        Edit::Remove => &mut cmd,
    };
    let updated = checked(cmd.output().context(MISSING)?)?;
    std::fs::write(&path, updated).with_context(|| format!("writing {}", thread.file.display()))
}
