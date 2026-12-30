//! `faz web` — the same engine as the TUI, served as a local web app.
//!
//! Security model: the server binds 127.0.0.1 only and every API/WS
//! request must carry a per-run random token (header `x-faz-token`, or
//! `?token=` for the WebSocket and the initial page link). The API can
//! write to source files (replies, completes), so an unauthenticated
//! localhost port would hand that power to any local process or a
//! CSRF'd browser tab.

mod log;
mod server;
mod snapshot;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;

use crate::core::engine::Engine;
use crate::core::manifest::Manifest;
use crate::core::review;

const TICK: Duration = Duration::from_millis(50);
/// PTY size for the watcher when no terminal drives it. Wide enough that
/// compilers don't wrap their output awkwardly in the log.
const PTY_ROWS: u16 = 40;
const PTY_COLS: u16 = 120;

pub struct Shared {
    pub engine: Mutex<Engine>,
    /// Wake signal for sockets: (snapshot generation, newest log seq).
    pub updates: watch::Sender<(u64, u64)>,
    snap_gen: AtomicU64,
    pub token: String,
    /// Resolved once at startup, exactly like the TUI does.
    pub identity: Option<(String, String)>,
    /// The built SPA (FAZ_WEB_DIST, a store path in the wrapped faz).
    pub dist: Option<PathBuf>,
    pub shutdown: watch::Sender<bool>,
}

impl Shared {
    /// Bump after a mutation (reply/complete) so sockets resend the snapshot.
    pub fn bump_snapshot(&self) {
        let generation = self.snap_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let seq = self.engine.lock().unwrap().log_seq();
        let _ = self.updates.send_replace((generation, seq));
    }
}

pub fn run(manifest: Option<Manifest>, root: PathBuf, port: u16) -> anyhow::Result<()> {
    let identity = review::identity_source(&root).map(|(name, source)| (name, source.to_string()));
    let mut engine = Engine::new(manifest, root)?;
    engine.start_watcher(PTY_ROWS, PTY_COLS)?;

    let dist = std::env::var_os("FAZ_WEB_DIST").map(PathBuf::from);
    if dist.is_none() {
        eprintln!(
            "faz web: FAZ_WEB_DIST is unset — serving the API only \
             (use the wrapped faz, or point FAZ_WEB_DIST at a built web/dist)"
        );
    }

    let (updates, _) = watch::channel((0u64, 0u64));
    let (shutdown, _) = watch::channel(false);
    let shared = Arc::new(Shared {
        engine: Mutex::new(engine),
        updates,
        snap_gen: AtomicU64::new(0),
        token: format!("{:032x}", rand::random::<u128>()),
        identity,
        dist,
        shutdown,
    });

    // Supervision heartbeat on a plain thread — the engine is synchronous
    // and must keep ticking whether or not any socket is connected.
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let shared = Arc::clone(&shared);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let (ticked, seq) = {
                    let mut engine = shared.engine.lock().unwrap();
                    let ticked = engine.tick();
                    (ticked, engine.log_seq())
                };
                if let Some(err) = ticked.error {
                    eprintln!("faz web: {err}");
                }
                if ticked.review || ticked.status {
                    shared.snap_gen.fetch_add(1, Ordering::SeqCst);
                }
                if ticked.review || ticked.status || ticked.log {
                    let generation = shared.snap_gen.load(Ordering::SeqCst);
                    let _ = shared.updates.send_replace((generation, seq));
                }
                std::thread::sleep(TICK);
            }
        })
    };

    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(server::serve(Arc::clone(&shared), port));

    // Deterministic teardown: reap the watcher group before exiting (the
    // Arc'd engine has no reliable Drop point at process exit).
    stop.store(true, Ordering::Relaxed);
    let _ = ticker.join();
    shared.engine.lock().unwrap().stop_watcher();
    result
}
