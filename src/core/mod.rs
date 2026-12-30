//! The headless faz core: everything a frontend needs and nothing a
//! frontend draws. No module here may depend on a rendering or transport
//! stack (ratatui, axum, ...) — that's the boundary that lets the TUI and
//! the web panel share one engine.

pub mod context;
pub mod crs;
pub mod engine;
pub mod gitreview;
pub mod group;
pub mod manifest;
pub mod review;
pub mod status;
pub mod watcher;
