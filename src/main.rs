mod core;
mod tui;
mod web;

use std::path::PathBuf;

use ratatui_themes::{Theme, ThemeName};

use crate::core::{gitreview, manifest, review, status};
use crate::tui::{app, prefs};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {}
        Some("status") => {
            let json = args.iter().any(|a| a == "--json");
            match status::run(&find_project_root(), json) {
                Ok(code) => std::process::exit(code),
                // Not 1: a gate that couldn't look is broken, not blocked.
                Err(err) => {
                    eprintln!("faz status: {err:#}");
                    std::process::exit(2);
                }
            }
        }
        Some("whoami") => match review::identity_source(&find_project_root()) {
            Some((user, source)) => {
                println!("{user} (from {source})");
                std::process::exit(0);
            }
            None => {
                eprintln!("no identity — set FAZ_USER or `git config github.user`");
                std::process::exit(1);
            }
        },
        Some("review") => {
            let code = match args.get(1).map(String::as_str) {
                Some("start") => gitreview::start(&find_project_root()),
                Some("end") => gitreview::end(&find_project_root()),
                _ => {
                    eprintln!("usage: faz review start   cut a review-<user>-<hash> branch");
                    eprintln!("       faz review end     commit comments, push, open the PR");
                    2
                }
            };
            std::process::exit(code);
        }
        Some("web") => {
            let port = match parse_port(&args) {
                Ok(port) => port,
                Err(msg) => {
                    eprintln!("faz web: {msg}");
                    eprintln!("usage: faz web [--port N]");
                    std::process::exit(2);
                }
            };
            let manifest = manifest::Manifest::from_env()?;
            return web::run(manifest, find_project_root(), port);
        }
        Some(other) => {
            eprintln!("faz: unknown command `{other}`");
            eprintln!("usage: faz                  open the panel");
            eprintln!("       faz web [--port N]   serve the panel as a local web app");
            eprintln!("       faz status [--json]  exit 1 if open reviews block, listing who acts");
            eprintln!("       faz whoami           print the resolved identity and its source");
            eprintln!("       faz review start|end reader workflow: branch, comment, push, PR");
            std::process::exit(2);
        }
    }

    let manifest = manifest::Manifest::from_env()?;
    let root = find_project_root();
    // Before ratatui::init: the theme probe talks to the terminal directly.
    let theme = resolve_theme();

    // Also before: a failed first scan should print to a normal screen.
    let app = app::App::new(manifest, root, theme)?;

    let mut terminal = ratatui::init();
    let result = app.run(&mut terminal);
    ratatui::restore();
    result
}

fn resolve_theme() -> Theme {
    if let Ok(spec) = std::env::var("FAZ_THEME") {
        let name = match spec.to_lowercase().as_str() {
            "light" => Some(ThemeName::CatppuccinLatte),
            "dark" => Some(ThemeName::CatppuccinMocha),
            other => other.parse::<ThemeName>().ok(),
        };
        if let Some(name) = name {
            return Theme::new(name);
        }
    }
    if let Some(name) = prefs::load_theme() {
        return Theme::new(name);
    }
    match terminal_light::luma() {
        Ok(luma) if luma <= 0.6 => Theme::new(ThemeName::CatppuccinMocha),
        _ => Theme::new(ThemeName::CatppuccinLatte),
    }
}

/// `--port N` from the argument list; 0 (a random free port) by default.
fn parse_port(args: &[String]) -> Result<u16, String> {
    match args.iter().position(|a| a == "--port") {
        None => Ok(0),
        Some(i) => args
            .get(i + 1)
            .ok_or_else(|| "--port needs a value".to_string())?
            .parse()
            .map_err(|_| "invalid --port value".to_string()),
    }
}

/// Walk up from the cwd to the nearest `.git`; fall back to the cwd.
/// The one piece of configuration that cannot be baked in at build time.
fn find_project_root() -> PathBuf {
    let cwd = std::env::current_dir().expect("cannot read cwd");
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(PathBuf::from)
        .unwrap_or(cwd)
}
