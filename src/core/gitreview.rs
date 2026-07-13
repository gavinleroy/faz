//! `faz review start` / `faz review end` — the project-reader workflow.
//!
//! A reader (someone who reviews code but won't write any) runs `start`,
//! which cuts a `review-<username>-<hash>` branch from HEAD; they leave CR
//! comments; `end` commits everything as "review", pushes the branch, opens
//! a PR via `gh`, and returns them to the branch they started from.

use std::path::Path;
use std::process::Command;

use crate::core::review;

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn fail(msg: &str) -> i32 {
    eprintln!("faz review: {msg}");
    1
}

pub fn start(root: &Path) -> i32 {
    if git(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return fail("not a git repository");
    }
    let head = match git(root, &["rev-parse", "--short", "HEAD"]) {
        Ok(h) => h,
        Err(_) => return fail("no commits yet — nothing to review"),
    };
    let user = review::identity(root);
    if user.is_empty() {
        return fail("cannot determine your username — set FAZ_USER or `git config github.user`");
    }
    let branch = format!("review-{user}-{head}");
    let base = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();

    if let Err(err) = git(root, &["switch", "-c", &branch]) {
        if err.contains("already exists") {
            return fail(&format!(
                "branch `{branch}` already exists — resume it with `git switch {branch}`"
            ));
        }
        return fail(&err);
    }
    // Remember where the reviewer came from, and what HEAD was, in git's own
    // per-branch config: `end` uses these to return home and detect no-ops.
    let _ = git(
        root,
        &["config", &format!("branch.{branch}.faz-review-base"), &base],
    );
    let _ = git(
        root,
        &[
            "config",
            &format!("branch.{branch}.faz-review-start"),
            &head,
        ],
    );

    println!("on review branch `{branch}` (from `{base}`)");
    println!("leave CR comments — in $EDITOR or with faz — then run: faz review end");
    0
}

pub fn end(root: &Path) -> i32 {
    let branch = match git(root, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(b) => b,
        Err(_) => return fail("not a git repository"),
    };
    if !branch.starts_with("review-") {
        return fail(&format!(
            "`{branch}` is not a review branch — start one with `faz review start`"
        ));
    }

    // Commit everything the reviewer touched.
    let dirty = git(root, &["status", "--porcelain"])
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if dirty {
        if let Err(err) = git(root, &["add", "-A"]) {
            return fail(&err);
        }
        if let Err(err) = git(root, &["commit", "-m", "review"]) {
            return fail(&err);
        }
    }

    // A review with nothing in it is a mistake, not a push.
    let started_at = git(
        root,
        &["config", &format!("branch.{branch}.faz-review-start")],
    )
    .ok();
    if let Some(start) = &started_at {
        if git(root, &["rev-parse", "--short", "HEAD"]).ok().as_deref() == Some(start) {
            return fail("no review comments were added — nothing to push");
        }
    }

    if let Err(err) = git(root, &["push", "-u", "origin", &branch]) {
        return fail(&format!("push failed: {err}"));
    }
    println!("pushed `{branch}` to origin");

    // The branch itself records the reviewer: review-<user>-<hash>.
    let user = branch
        .strip_prefix("review-")
        .and_then(|rest| rest.rsplit_once('-'))
        .map(|(user, _)| user.to_string())
        .unwrap_or_else(|| review::identity(root));
    // Same test seam as the ruleset install hook: `FAZ_GH` overrides the
    // `gh` binary so pipeline tests can stub PR creation without touching
    // the wrapped faz's baked `gh`.
    let gh = std::env::var("FAZ_GH").unwrap_or_else(|_| "gh".to_string());
    let pr = Command::new(gh)
        .current_dir(root)
        .args([
            "pr",
            "create",
            "--head",
            &branch,
            "--title",
            &format!("Code review by {user}"),
            "--body",
            &format!(
                "CR comments from `{user}`{}. Submitted with `faz review`.",
                started_at.map(|h| format!(" on `{h}`")).unwrap_or_default()
            ),
        ])
        .output();
    let mut code = 0;
    match pr {
        Ok(out) if out.status.success() => {
            let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
            println!("opened PR: {url}");
        }
        Ok(out) => {
            eprintln!(
                "faz review: branch pushed, but `gh pr create` failed:\n{}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            eprintln!("open it manually: gh pr create --head {branch}");
            code = 1;
        }
        Err(err) => {
            eprintln!("faz review: branch pushed, but gh is unavailable ({err})");
            eprintln!("open the PR manually: gh pr create --head {branch}");
            code = 1;
        }
    }

    // Take the reviewer back where they started.
    let base = git(
        root,
        &["config", &format!("branch.{branch}.faz-review-base")],
    )
    .ok();
    match base.as_deref() {
        Some(base) if !base.is_empty() && base != "HEAD" => match git(root, &["switch", base]) {
            Ok(_) => println!("back on `{base}`"),
            Err(err) => eprintln!("faz review: could not switch back to `{base}`: {err}"),
        },
        _ => {}
    }
    code
}
