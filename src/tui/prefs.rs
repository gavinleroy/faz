//! Per-user preferences. Themes are personal, not project config, so they
//! live in the XDG config dir — never in the manifest.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use ratatui_themes::ThemeName;

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        .map(|dir| dir.join("faz"))
}

pub fn load_theme() -> Option<ThemeName> {
    load_theme_from(&config_dir()?.join("theme"))
}

pub fn save_theme(name: ThemeName) -> anyhow::Result<()> {
    let dir = config_dir().context("no config directory")?;
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    save_theme_to(&dir.join("theme"), name)
}

fn load_theme_from(path: &Path) -> Option<ThemeName> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn save_theme_to(path: &Path, name: ThemeName) -> anyhow::Result<()> {
    fs::write(path, format!("{}\n", name.slug()))
        .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_round_trips() {
        let dir = std::env::temp_dir().join(format!("faz-prefs-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("theme");
        save_theme_to(&path, ThemeName::GruvboxLight).unwrap();
        assert_eq!(load_theme_from(&path), Some(ThemeName::GruvboxLight));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_file_is_none() {
        assert_eq!(load_theme_from(Path::new("/nonexistent/faz/theme")), None);
    }
}
