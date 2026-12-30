//! The headless engine: review state, watcher supervision, and the
//! auto-rescan pipeline. Frontends own an `Engine`, call `tick()` from
//! their own loop, and render whatever they like from its state — the
//! engine never draws and never blocks.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::core::manifest::Manifest;
use crate::core::review::{self, ReviewState};
use crate::core::watcher::{self, WatcherEvent, WatcherHandle};

/// Building-pane scrollback cap. The buffer is the seam future structured
/// error parsers fold over; keep it a first-class store, not UI state.
const RING_CAPACITY: usize = 10_000;

const RESCAN_DEBOUNCE: Duration = Duration::from_millis(250);

pub enum WatcherStatus {
    NotConfigured,
    Running,
    Exited(Option<u32>),
}

/// One watcher output line, both faces: `ansi` for color-preserving
/// displays (the web log), `plain` for parsers and text fallbacks. `seq`
/// is monotonically increasing across the whole run, so consumers that
/// stream incrementally (a WebSocket) can resume from where they left off
/// even after the ring buffer has dropped older lines.
pub struct LogLine {
    pub seq: u64,
    pub ansi: String,
    pub plain: String,
}

/// What one `tick()` changed, so frontends react without re-diffing state.
#[derive(Default)]
pub struct Ticked {
    /// The review state was re-spliced: list entries may have moved.
    pub review: bool,
    /// New watcher output lines landed in the log.
    pub log: bool,
    /// The watcher started, exited, or was rescheduled.
    pub status: bool,
    /// An error worth surfacing (a failed respawn or rescan).
    pub error: Option<String>,
}

pub struct Engine {
    pub root: PathBuf,
    pub manifest: Option<Manifest>,
    pub review: ReviewState,
    pub status: WatcherStatus,
    /// The watcher should always be running: when it exits, the engine
    /// respawns it with exponential backoff (a broken command can't
    /// respawn-loop hot).
    pub restart_attempts: u32,
    pub next_restart_at: Option<Instant>,
    /// ANSI-stripped-and-kept output lines (see LogLine).
    pub log: VecDeque<LogLine>,
    log_seq: u64,
    watcher: Option<WatcherHandle>,
    watcher_started: Option<Instant>,
    /// Last known PTY size, reused on respawn.
    pty_rows: u16,
    pty_cols: u16,
    /// Terminal emulation of the watcher's PTY output: the TUI's Building
    /// pane renders this screen grid, so clears and colors behave like a
    /// real terminal (the log above stays as the parser seam).
    term: Option<vt100::Parser>,
    /// Auto-rescan: file-change events feed a debounced dirty set; changed
    /// files are re-parsed and spliced into the review state.
    fs_events: Option<Receiver<notify::Result<notify::Event>>>,
    _fs_watcher: Option<RecommendedWatcher>,
    fs_ignore: Gitignore,
    dirty_files: HashSet<PathBuf>,
    dirty_since: Option<Instant>,
    /// A frontend is mid-edit (e.g. composing a reply): defer rescan
    /// splices so the state can't shift under it.
    hold_rescan: bool,
}

impl Engine {
    pub fn new(manifest: Option<Manifest>, root: PathBuf) -> anyhow::Result<Self> {
        let review = review::scan(&root)?;
        // Best-effort: no auto-rescan on platforms where watching fails.
        let (fs_watcher, fs_events) = match spawn_fs_watcher(&root) {
            Ok((w, rx)) => (Some(w), Some(rx)),
            Err(_) => (None, None),
        };
        let fs_ignore = build_gitignore(&root);
        Ok(Self {
            root,
            manifest,
            review,
            status: WatcherStatus::NotConfigured,
            restart_attempts: 0,
            next_restart_at: None,
            log: VecDeque::new(),
            log_seq: 0,
            watcher: None,
            watcher_started: None,
            pty_rows: 24,
            pty_cols: 80,
            term: None,
            fs_events,
            _fs_watcher: fs_watcher,
            fs_ignore,
            dirty_files: HashSet::new(),
            dirty_since: None,
            hold_rescan: false,
        })
    }

    /// Spawn the watcher at the given PTY size. A no-op without a manifest
    /// (review-only mode).
    pub fn start_watcher(&mut self, rows: u16, cols: u16) -> anyhow::Result<()> {
        self.pty_rows = rows;
        self.pty_cols = cols;
        self.spawn_watcher()
    }

    fn spawn_watcher(&mut self) -> anyhow::Result<()> {
        let Some(manifest) = &self.manifest else {
            return Ok(()); // review-only mode
        };
        let handle = watcher::spawn(
            &manifest.watcher.exec,
            &self.root,
            self.pty_rows,
            self.pty_cols,
        )?;
        self.watcher = Some(handle);
        // Fresh emulator per spawn: the child assumes a blank screen.
        self.term = Some(vt100::Parser::new(self.pty_rows, self.pty_cols, 0));
        self.status = WatcherStatus::Running;
        self.watcher_started = Some(Instant::now());
        Ok(())
    }

    /// One supervision step: drain watcher output, respawn if due, fold
    /// file events into the dirty set, splice settled rescans.
    pub fn tick(&mut self) -> Ticked {
        let mut ticked = Ticked::default();
        self.drain_watcher(&mut ticked);
        self.maybe_restart_watcher(&mut ticked);
        self.drain_fs_events();
        self.maybe_apply_rescan(&mut ticked);
        ticked
    }

    pub fn term_screen(&self) -> Option<&vt100::Screen> {
        self.term.as_ref().map(|t| t.screen())
    }

    pub fn resize_pty(&mut self, rows: u16, cols: u16) {
        self.pty_rows = rows;
        self.pty_cols = cols;
        if let Some(handle) = &self.watcher {
            handle.resize(rows, cols);
        }
        if let Some(term) = &mut self.term {
            term.screen_mut().set_size(rows, cols);
        }
    }

    /// Defer rescan splices while a frontend edit is in flight.
    pub fn set_hold_rescan(&mut self, hold: bool) {
        self.hold_rescan = hold;
    }

    /// Sequence number of the newest log line (0 = none yet).
    pub fn log_seq(&self) -> u64 {
        self.log_seq
    }

    /// Stop supervising: reap the watcher group and cancel any pending
    /// restart. The web server calls this on shutdown — unlike the TUI,
    /// its Engine sits in an Arc where Drop timing isn't guaranteed
    /// before process exit.
    pub fn stop_watcher(&mut self) {
        self.watcher = None; // WatcherHandle::Drop reaps the group
        self.next_restart_at = None;
        self.status = WatcherStatus::NotConfigured;
    }

    /// Full re-scan of the project (manual `R`, post-`$EDITOR`).
    pub fn rescan(&mut self) -> anyhow::Result<()> {
        self.review = review::scan(&self.root)?;
        Ok(())
    }

    /// Per-file splice — the cheap update after we know exactly which file
    /// changed (reply/complete write, or a settled notify event). Same call
    /// the auto-rescan tick uses, exposed so frontends can trigger it
    /// synchronously right after they've written to a file.
    pub fn rescan_file(&mut self, rel: &Path) -> anyhow::Result<()> {
        review::rescan_files(&mut self.review, &self.root, &[rel.to_path_buf()])
    }

    fn drain_watcher(&mut self, ticked: &mut Ticked) {
        let Some(handle) = &self.watcher else { return };
        let mut events = Vec::new();
        while let Ok(ev) = handle.rx.try_recv() {
            events.push(ev);
        }
        for ev in events {
            match ev {
                WatcherEvent::Chunk(bytes) => {
                    if let Some(term) = &mut self.term {
                        term.process(&bytes);
                    }
                }
                WatcherEvent::Line { ansi, plain } => {
                    if self.log.len() == RING_CAPACITY {
                        self.log.pop_front();
                    }
                    self.log_seq += 1;
                    self.log.push_back(LogLine {
                        seq: self.log_seq,
                        ansi,
                        plain,
                    });
                    ticked.log = true;
                }
                WatcherEvent::Exited(code) => {
                    self.status = WatcherStatus::Exited(code);
                    ticked.status = true;
                    if self.manifest.is_some() {
                        self.schedule_restart();
                    }
                }
            }
        }
    }

    /// Respawn the watcher once its backoff delay has elapsed.
    fn maybe_restart_watcher(&mut self, ticked: &mut Ticked) {
        let Some(at) = self.next_restart_at else {
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.next_restart_at = None;
        self.watcher = None; // group is already dead; Drop returns fast
        match self.spawn_watcher() {
            Ok(()) => ticked.status = true,
            Err(err) => {
                ticked.error = Some(format!("watcher restart failed: {err}"));
                self.schedule_restart();
            }
        }
    }

    fn schedule_restart(&mut self) {
        // A run that survived a while was healthy: start backoff over.
        if self
            .watcher_started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.restart_attempts = 0;
        }
        let delay = restart_delay(self.restart_attempts);
        self.restart_attempts += 1;
        self.next_restart_at = Some(Instant::now() + delay);
    }

    /// Collect changed paths into the dirty set (debounce starts anew on
    /// every event, so a save-burst settles before we re-parse).
    fn drain_fs_events(&mut self) {
        let Some(rx) = &self.fs_events else { return };
        let mut paths = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let Ok(event) = event {
                paths.extend(event.paths);
            }
        }
        for path in paths {
            let Ok(rel) = path.strip_prefix(&self.root) else {
                continue;
            };
            if rel.as_os_str().is_empty() || is_rescan_denylisted(rel) {
                continue;
            }
            if self
                .fs_ignore
                .matched_path_or_any_parents(rel, path.is_dir())
                .is_ignore()
            {
                continue;
            }
            // The ignore rules themselves changed: rebuild the matcher.
            if rel == Path::new(".gitignore")
                || review::IGNORE_FILES
                    .iter()
                    .any(|name| rel == Path::new(name))
            {
                self.fs_ignore = build_gitignore(&self.root);
            }
            self.dirty_files.insert(rel.to_path_buf());
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Splice re-parsed files into the review state once events settle.
    /// Deferred while a frontend holds the rescan (e.g. composing a reply).
    fn maybe_apply_rescan(&mut self, ticked: &mut Ticked) {
        if self.dirty_files.is_empty() || self.hold_rescan {
            return;
        }
        if self
            .dirty_since
            .is_none_or(|t| t.elapsed() < RESCAN_DEBOUNCE)
        {
            return;
        }
        let files: Vec<PathBuf> = self.dirty_files.drain().collect();
        if let Err(err) = review::rescan_files(&mut self.review, &self.root, &files) {
            ticked.error = Some(format!("rescan failed: {err:#}"));
        }
        self.dirty_since = None;
        ticked.review = true;
    }
}

fn spawn_fs_watcher(
    root: &Path,
) -> anyhow::Result<(RecommendedWatcher, Receiver<notify::Result<notify::Event>>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

/// Gitignore matcher for rescan events, mirroring the initial scan's walker
/// (which honors these files natively). Root-level files only.
fn build_gitignore(root: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    builder.add(root.join(".gitignore"));
    for name in review::IGNORE_FILES {
        builder.add(root.join(name));
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Never rescan on churn from these, regardless of gitignore.
fn is_rescan_denylisted(rel: &Path) -> bool {
    rel.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".git" | ".faz" | "target" | "node_modules" | ".direnv")
        )
    }) || rel
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("result"))
}

/// Exponential backoff for watcher respawns: 500ms doubling to a 30s cap.
fn restart_delay(attempt: u32) -> Duration {
    let base = Duration::from_millis(500);
    let cap = Duration::from_secs(30);
    base.saturating_mul(2u32.saturating_pow(attempt.min(16)))
        .min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_backoff_doubles_to_cap() {
        assert_eq!(restart_delay(0), Duration::from_millis(500));
        assert_eq!(restart_delay(1), Duration::from_secs(1));
        assert_eq!(restart_delay(3), Duration::from_secs(4));
        assert_eq!(restart_delay(6), Duration::from_secs(30)); // 32s capped
        assert_eq!(restart_delay(60), Duration::from_secs(30));
    }
}
