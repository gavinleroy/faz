use std::fs;

use anyhow::Context;
use serde::Deserialize;

/// Project configuration baked in by `buildFazProject` and handed to the
/// binary via the `FAZ_MANIFEST` environment variable (a store path).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub schema_version: u32,
    pub name: String,
    pub watcher: Watcher,
}

#[derive(Debug, Deserialize)]
pub struct Watcher {
    /// Absolute path to the watcher wrapper executable.
    pub exec: String,
}

impl Manifest {
    /// `None` when FAZ_MANIFEST is unset: faz still runs, review-panel only.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(path) = std::env::var_os("FAZ_MANIFEST") else {
            return Ok(None);
        };
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("reading FAZ_MANIFEST {}", path.to_string_lossy()))?;
        let manifest: Manifest = serde_json::from_str(&raw).context("parsing faz manifest")?;
        anyhow::ensure!(
            manifest.schema_version == 1,
            "unsupported manifest schemaVersion {} (this faz supports 1)",
            manifest.schema_version
        );
        Ok(Some(manifest))
    }
}
