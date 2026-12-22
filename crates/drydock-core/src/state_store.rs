use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use drydock_manifest::{DrydockConfig, LocalState};
use drydock_win::rename_with_retry;

use crate::error::CoreError;
use crate::paths::PathLayout;

/// Atomically writes `bytes` to `path` via `<path>.tmp` -> `sync_all` -> retryable `rename`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| CoreError::io_path("创建目录", parent, e))?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp).map_err(|e| CoreError::io_path("创建临时文件", &tmp, e))?;
        file.write_all(bytes)
            .map_err(|e| CoreError::io_path("写入文件", &tmp, e))?;
        file.sync_all()
            .map_err(|e| CoreError::io_path("刷新文件落盘", &tmp, e))?;
    }
    rename_with_retry(&tmp, path).map_err(|e| CoreError::io_path("写入目标文件", path, e))?;
    Ok(())
}

pub fn load_config(layout: &PathLayout) -> Result<DrydockConfig, CoreError> {
    let path = layout.config_file();
    if !path.is_file() {
        return Ok(DrydockConfig::default());
    }
    let text = fs::read_to_string(&path).map_err(|e| CoreError::io_path("读取配置", &path, e))?;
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
    let bytes = fs::read(&path).map_err(|e| CoreError::io_path("读取状态", &path, e))?;
    Ok(LocalState::from_json_bytes(&bytes)?)
}

pub fn save_state(layout: &PathLayout, state: &LocalState) -> Result<(), CoreError> {
    let bytes = serde_json::to_vec_pretty(state)?;
    write_atomic(&layout.state_file(), &bytes)
}
