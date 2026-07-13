use std::io::Read;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

// 200ms per review: SIGTERM usually lands in tens of milliseconds, so this
// keeps guaranteed cleanup while making `q` feel instant.
const KILL_GRACE: Duration = Duration::from_millis(200);

/// Events flowing from the watcher child to the engine.
pub enum WatcherEvent {
    /// Raw PTY bytes, exactly as the child wrote them — the display path
    /// feeds these to a vt100 emulator so clears/colors render faithfully.
    Chunk(Vec<u8>),
    /// One complete output line, in both forms: `ansi` keeps the escape
    /// codes (color-preserving displays, e.g. the web log), `plain` is
    /// stripped — the seam future structured error parsers fold over.
    Line {
        ansi: String,
        plain: String,
    },
    Exited(Option<u32>),
}

pub struct WatcherHandle {
    pub rx: Receiver<WatcherEvent>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
}

impl WatcherHandle {
    pub fn resize(&self, rows: u16, cols: u16) {
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }
}

/// Teardown lives in Drop so every exit path — normal quit or a `?` error
/// bubbling out of the event loop — reaps the watcher and its whole subtree
/// (cargo watch -> cargo -> rustc), not just the leader.
impl Drop for WatcherHandle {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // portable-pty spawns the child via setsid, so pid == pgid.
            let pgid = -(pid as i32);
            unsafe { libc::kill(pgid, libc::SIGTERM) };
            let deadline = Instant::now() + KILL_GRACE;
            while Instant::now() < deadline {
                if unsafe { libc::kill(pgid, 0) } != 0 {
                    return; // group is gone
                }
                thread::sleep(Duration::from_millis(50));
            }
            unsafe { libc::kill(pgid, libc::SIGKILL) };
            return;
        }
        let _ = self.killer.kill();
    }
}

/// Both faces of one output line: `ansi` verbatim (minus the newline),
/// `plain` with escape codes stripped.
fn frame_line(bytes: &[u8]) -> WatcherEvent {
    let clean = strip_ansi_escapes::strip(bytes);
    WatcherEvent::Line {
        ansi: String::from_utf8_lossy(bytes).into_owned(),
        plain: String::from_utf8_lossy(&clean).into_owned(),
    }
}

/// Spawn the resident watch command under a PTY rooted at the project.
pub fn spawn(exec: &str, cwd: &Path, rows: u16, cols: u16) -> anyhow::Result<WatcherHandle> {
    let pty = native_pty_system();
    let pair = pty.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;

    let mut cmd = CommandBuilder::new(exec);
    cmd.cwd(cwd);
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);

    let killer = child.clone_killer();
    let pid = child.process_id();
    let mut reader = pair.master.try_clone_reader()?;
    let (tx, rx) = mpsc::channel();

    // Reader thread: PTY bytes -> framed lines. Exits on EOF (child gone).
    let line_tx = tx.clone();
    thread::spawn(move || {
        let mut pending: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if line_tx
                .send(WatcherEvent::Chunk(buf[..n].to_vec()))
                .is_err()
            {
                return;
            }
            pending.extend_from_slice(&buf[..n]);
            while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = pending.drain(..=pos).collect();
                line.pop(); // \n
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line_tx.send(frame_line(&line)).is_err() {
                    return;
                }
            }
        }
        // Flush a trailing unterminated line, if any.
        if !pending.is_empty() {
            let _ = line_tx.send(frame_line(&pending));
        }
    });

    // Wait thread: report the exit status.
    thread::spawn(move || {
        let code = child.wait().ok().map(|status| status.exit_code());
        let _ = tx.send(WatcherEvent::Exited(code));
    });

    Ok(WatcherHandle {
        rx,
        master: pair.master,
        killer,
        pid,
    })
}
