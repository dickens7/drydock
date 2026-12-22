use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use drydock_manifest::{DrydockConfig, LocalState};

use crate::error::CoreError;
use crate::paths::PathLayout;

/// Atomically writes `bytes` to `path` via `<path>.tmp` -> `sync_all` -> `rename`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_config(layout: &PathLayout) -> Result<DrydockConfig, CoreError> {
    let path = layout.config_file();
    if !path.is_file() {
        return Ok(DrydockConfig::default());
    }
    let text = fs::read_to_string(path)?;
    Ok(DrydockConfig::from_toml_str(&text)?)
}

pub fn save_config(layout: &PathLayout, cfg: &DrydockConfig) -> Result<(), CoreError> {
    let text = cfg.to_toml_string()?;
    write_atomic(&layout.config_file(), text.as_bytes())
}

pub fn load_state(layout: &PathLayout) -> Result<LocalState, CoreError> {
    let path = layout.state_file();
    if !path.is_file() {
        return Ok(LocalState::default());
    }
    let bytes = fs::read(path)?;
    Ok(LocalState::from_json_bytes(&bytes)?)
}

pub fn save_state(layout: &PathLayout, state: &LocalState) -> Result<(), CoreError> {
    let bytes = serde_json::to_vec_pretty(state)?;
    write_atomic(&layout.state_file(), &bytes)
}
