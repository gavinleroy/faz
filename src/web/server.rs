use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tokio::net::TcpListener;

use super::{log, snapshot, Shared};
use crate::core::context;
use crate::core::engine::{Engine, LogLine};
use crate::core::review::{self, ReviewState, Thread};

/// Log lines replayed to a socket on connect.
const LOG_BACKLOG: usize = 200;

pub async fn serve(shared: Arc<Shared>, port: u16) -> anyhow::Result<()> {
    let router = router(Arc::clone(&shared));
    // 127.0.0.1 only — the API writes to source files.
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let url = format!("http://{}/?token={}", listener.local_addr()?, shared.token);
    println!("faz web: {url}");
    open_browser(&url);

    // SIGINT *and* SIGTERM: either must reap the watcher group on the way
    // out (a plain `kill` would otherwise orphan the watch command).
    let signal_shared = Arc::clone(&shared);
    tokio::spawn(async move {
        let ctrl_c = tokio::signal::ctrl_c();
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
            tokio::select! {
                _ = ctrl_c => {}
                _ = term.recv() => {}
            }
        }
        #[cfg(not(unix))]
        let _ = ctrl_c.await;
        println!("faz web: shutting down");
        let _ = signal_shared.shutdown.send(true);
    });

    let mut shutdown = shared.shutdown.subscribe();
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = shutdown.changed().await;
        })
        .await?;
    Ok(())
}

fn router(shared: Arc<Shared>) -> Router {
    // Token-gated routes first; the .layer call wraps only what's above it.
    Router::new()
        .route("/api/state", get(api_state))
        .route("/api/context", get(api_context))
        .route("/api/reply", post(api_reply))
        .route("/api/complete", post(api_complete))
        .route("/ws", get(ws_upgrade))
        .layer(middleware::from_fn_with_state(Arc::clone(&shared), auth))
        .route("/", get(index))
        .route("/assets/{*path}", get(asset))
        .with_state(shared)
}

/// Token check: `x-faz-token` header (fetch) or `?token=` (the WebSocket
/// and the initial page link — browsers can't set headers there).
async fn auth(State(shared): State<Arc<Shared>>, req: Request, next: Next) -> Response {
    let header_ok = req
        .headers()
        .get("x-faz-token")
        .and_then(|v| v.to_str().ok())
        == Some(shared.token.as_str());
    let query_ok = req.uri().query().is_some_and(|q| {
        q.split('&')
            .any(|kv| kv.strip_prefix("token=") == Some(shared.token.as_str()))
    });
    if header_ok || query_ok {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "missing or invalid token").into_response()
    }
}

async fn api_state(State(shared): State<Arc<Shared>>) -> Response {
    let engine = shared.engine.lock().unwrap();
    Json(snapshot::build(&engine, shared.identity.as_ref())).into_response()
}

#[derive(Deserialize)]
struct ContextQuery {
    file: PathBuf,
    line: usize,
}

async fn api_context(State(shared): State<Arc<Shared>>, Query(q): Query<ContextQuery>) -> Response {
    // The path comes from the client: only repo-relative plain paths.
    if !is_safe_rel(&q.file) {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    }
    let engine = shared.engine.lock().unwrap();
    match context::file_context(&engine.review, &engine.root, &q.file, q.line) {
        Ok((rows, active)) => {
            Json(serde_json::json!({ "rows": rows, "active": active })).into_response()
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            format!("cannot read {}: {err}", q.file.display()),
        )
            .into_response(),
    }
}

/// How the SPA names a thread across the wire. Indices go stale the moment
/// a rescan splices; this key survives everything except the thread itself
/// moving — and then the on-disk marker validation is the last guard.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadKey {
    file: PathBuf,
    line: usize,
    kind: String,
    assignee: String,
}

fn resolve<'a>(review: &'a ReviewState, key: &ThreadKey) -> Option<&'a Thread> {
    review.threads.iter().find(|t| {
        t.file == key.file
            && t.line == key.line
            && t.kind.label() == key.kind
            && t.assignee == key.assignee
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyRequest {
    #[serde(flatten)]
    key: ThreadKey,
    text: String,
}

const NO_IDENTITY: &str = "no identity — set FAZ_USER or `git config github.user`";

async fn api_reply(State(shared): State<Arc<Shared>>, Json(req): Json<ReplyRequest>) -> Response {
    if req.text.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "empty reply").into_response();
    }
    let result = {
        let mut engine = shared.engine.lock().unwrap();
        let me = engine.review.me.clone();
        if me.is_empty() {
            return (StatusCode::FORBIDDEN, NO_IDENTITY).into_response();
        }
        let Some(thread) = resolve(&engine.review, &req.key).cloned() else {
            return (StatusCode::CONFLICT, "thread moved — refresh and retry").into_response();
        };
        let result = review::append_reply(&engine.root, &thread, &me, &req.text);
        if result.is_ok() {
            engine.rescan_file(&thread.file);
        }
        result
    };
    match result {
        Ok(()) => {
            shared.bump_snapshot();
            StatusCode::NO_CONTENT.into_response()
        }
        Err(err) => (StatusCode::CONFLICT, err.to_string()).into_response(),
    }
}

async fn api_complete(State(shared): State<Arc<Shared>>, Json(key): Json<ThreadKey>) -> Response {
    let result = {
        let mut engine = shared.engine.lock().unwrap();
        let me = engine.review.me.clone();
        if me.is_empty() {
            return (StatusCode::FORBIDDEN, NO_IDENTITY).into_response();
        }
        let Some(thread) = resolve(&engine.review, &key).cloned() else {
            return (StatusCode::CONFLICT, "thread moved — refresh and retry").into_response();
        };
        // Same rule as the TUI: only the owner or the assignee completes.
        if thread.author != me && thread.assignee != me {
            return (
                StatusCode::FORBIDDEN,
                format!(
                    "only {} or {} can complete this CR",
                    thread.author, thread.assignee
                ),
            )
                .into_response();
        }
        let result = review::complete_thread(&engine.root, &thread);
        if result.is_ok() {
            engine.rescan_file(&thread.file);
        }
        result
    };
    match result {
        Ok(()) => {
            shared.bump_snapshot();
            StatusCode::NO_CONTENT.into_response()
        }
        Err(err) => (StatusCode::CONFLICT, err.to_string()).into_response(),
    }
}

async fn ws_upgrade(State(shared): State<Arc<Shared>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, shared))
}

/// On connect: full snapshot + a log backlog. Afterwards: a fresh snapshot
/// whenever the generation moves, new log lines by sequence number.
async fn ws_loop(mut socket: WebSocket, shared: Arc<Shared>) {
    let mut updates = shared.updates.subscribe();
    let mut shutdown = shared.shutdown.subscribe();
    let (mut last_gen, _) = *updates.borrow_and_update();

    let (snap, backlog, mut last_seq) = {
        let engine = shared.engine.lock().unwrap();
        (
            snapshot_msg(&engine, &shared),
            log_msg(engine.log.iter().rev().take(LOG_BACKLOG).rev()),
            engine.log_seq(),
        )
    };
    if socket.send(Message::Text(snap.into())).await.is_err() {
        return;
    }
    if let Some(backlog) = backlog {
        if socket.send(Message::Text(backlog.into())).await.is_err() {
            return;
        }
    }

    loop {
        tokio::select! {
            changed = updates.changed() => {
                if changed.is_err() {
                    break;
                }
                let (generation, seq) = *updates.borrow_and_update();
                let (snap, lines) = {
                    let engine = shared.engine.lock().unwrap();
                    (
                        (generation != last_gen).then(|| snapshot_msg(&engine, &shared)),
                        (seq > last_seq)
                            .then(|| log_msg(engine.log.iter().filter(|l| l.seq > last_seq)))
                            .flatten(),
                    )
                };
                last_gen = generation;
                last_seq = seq;
                if let Some(snap) = snap {
                    if socket.send(Message::Text(snap.into())).await.is_err() {
                        break;
                    }
                }
                if let Some(lines) = lines {
                    if socket.send(Message::Text(lines.into())).await.is_err() {
                        break;
                    }
                }
            }
            _ = shutdown.changed() => break,
            msg = socket.recv() => {
                match msg {
                    None | Some(Err(_)) => break,
                    Some(Ok(_)) => {} // nothing flows client -> server on the socket
                }
            }
        }
    }
}

fn snapshot_msg(engine: &Engine, shared: &Shared) -> String {
    let snap = snapshot::build(engine, shared.identity.as_ref());
    serde_json::json!({ "type": "snapshot", "data": snap }).to_string()
}

fn log_msg<'a>(lines: impl Iterator<Item = &'a LogLine>) -> Option<String> {
    let lines: Vec<serde_json::Value> = lines
        .map(|l| serde_json::json!({ "seq": l.seq, "html": log::line_html(&l.ansi, &l.plain) }))
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(serde_json::json!({ "type": "log", "lines": lines }).to_string())
}

const NO_DIST_PAGE: &str = "<!doctype html><meta charset=\"utf-8\">\
<title>faz web</title><body style=\"font-family: system-ui; margin: 4rem\">\
<h1>faz web</h1><p>The web assets are not available: <code>FAZ_WEB_DIST</code> \
is unset or does not point at a built <code>web/dist</code>.</p>\
<p>Run the Nix-wrapped <code>faz</code>, or build the SPA with \
<code>pnpm build</code> and set <code>FAZ_WEB_DIST</code>.</p>";

async fn index(State(shared): State<Arc<Shared>>) -> Response {
    let Some(dist) = &shared.dist else {
        return (StatusCode::SERVICE_UNAVAILABLE, Html(NO_DIST_PAGE)).into_response();
    };
    match tokio::fs::read(dist.join("index.html")).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], bytes).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Html(NO_DIST_PAGE)).into_response(),
    }
}

async fn asset(State(shared): State<Arc<Shared>>, UrlPath(path): UrlPath<String>) -> Response {
    let Some(dist) = &shared.dist else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let rel = PathBuf::from(&path);
    if !is_safe_rel(&rel) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match tokio::fs::read(dist.join("assets").join(rel)).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, content_type(&path)),
                // Vite emits content-hashed asset names.
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Only plain relative components — no `..`, no roots, no prefixes.
fn is_safe_rel(path: &Path) -> bool {
    path.components().all(|c| matches!(c, Component::Normal(_))) && !path.as_os_str().is_empty()
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("html") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") | Some("map") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn open_browser(url: &str) {
    // CI and scripts set FAZ_NO_OPEN; a popped browser there is noise.
    if std::env::var_os("FAZ_NO_OPEN").is_some() {
        return;
    }
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::review::Kind;

    fn thread(file: &str, line: usize, kind: Kind, assignee: &str) -> Thread {
        Thread {
            kind,
            assignee: assignee.into(),
            author: "alice".into(),
            file: PathBuf::from(file),
            line,
            last_line: line,
            indent: String::new(),
            leader: "//".into(),
            body: "x".into(),
            replies: vec![],
        }
    }

    fn key(file: &str, line: usize, kind: &str, assignee: &str) -> ThreadKey {
        ThreadKey {
            file: PathBuf::from(file),
            line,
            kind: kind.into(),
            assignee: assignee.into(),
        }
    }

    #[test]
    fn thread_keys_resolve_exactly() {
        let review = ReviewState {
            me: "bob".into(),
            threads: vec![
                thread("a.rs", 3, Kind::Cr, "bob"),
                thread("a.rs", 9, Kind::CrSoon, "bob"),
            ],
            orphans: vec![],
        };
        assert!(resolve(&review, &key("a.rs", 3, "CR", "bob")).is_some());
        // Any drifted field misses: the client must refresh, not guess.
        assert!(resolve(&review, &key("a.rs", 4, "CR", "bob")).is_none());
        assert!(resolve(&review, &key("a.rs", 3, "CR-soon", "bob")).is_none());
        assert!(resolve(&review, &key("a.rs", 3, "CR", "carol")).is_none());
        assert!(resolve(&review, &key("b.rs", 3, "CR", "bob")).is_none());
    }

    #[test]
    fn path_safety_rejects_traversal_and_absolutes() {
        assert!(is_safe_rel(Path::new("src/app.rs")));
        assert!(is_safe_rel(Path::new("index-abc123.js")));
        assert!(!is_safe_rel(Path::new("../secrets")));
        assert!(!is_safe_rel(Path::new("a/../../b")));
        assert!(!is_safe_rel(Path::new("/etc/passwd")));
        assert!(!is_safe_rel(Path::new("")));
    }
}
