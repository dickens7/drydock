use std::fs;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use drydock_manifest::{DrydockConfig, LocalState, StoredPath, validate_rel_path};

use crate::error::CoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    /// All config, cache, logs, and default apps live under one configurable root directory.
    Portable { root: PathBuf },
    /// Config/cache live in `%LOCALAPPDATA%\Drydock`; apps install to configurable `default_install_root`.
    Standard,
}

#[derive(Debug, Clone)]
pub struct PathLayout {
    pub mode: RunMode,
    data_dir: PathBuf,
}

impl PathLayout {
    /// Detects Portable vs Standard mode:
    /// 1. Explicit `--root <PATH>` enters Portable mode at `<PATH>`.
    /// 2. Explicit `--portable` enters Portable mode next to the executable.
    /// 3. Presence of `portable.txt` next to the executable enters Portable mode
    ///    (empty file = exe directory; non-empty text = custom portable root path).
    /// 4. Otherwise uses Standard mode (`%LOCALAPPDATA%\Drydock` on Windows).
    pub fn detect(cli_portable: bool, cli_root: Option<PathBuf>) -> Result<Self, CoreError> {
        if let Some(root) = cli_root {
            return Ok(Self::portable(root));
        }

        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            if cli_portable {
                return Ok(Self::portable(exe_dir.to_path_buf()));
            }
            let marker = exe_dir.join("portable.txt");
            if marker.is_file() {
                let raw = fs::read_to_string(&marker).unwrap_or_default();
                let trimmed = raw.trim();
                let root = if trimmed.is_empty() {
                    exe_dir.to_path_buf()
                } else {
                    let p = PathBuf::from(trimmed);
                    if p.is_absolute() { p } else { exe_dir.join(p) }
                };
                return Ok(Self::portable(root));
            }
        }

        let base = BaseDirs::new()
            .map(|b| b.data_local_dir().join("Drydock"))
            .unwrap_or_else(|| PathBuf::from(".drydock"));
        Ok(Self {
            mode: RunMode::Standard,
            data_dir: base,
        })
    }

    pub fn portable(root: PathBuf) -> Self {
        let data_dir = root.join("data");
        Self {
            mode: RunMode::Portable { root },
            data_dir,
        }
    }

    pub fn standard_at(data_dir: PathBuf) -> Self {
        Self {
            mode: RunMode::Standard,
            data_dir,
        }
    }

    pub fn portable_root(&self) -> Option<&Path> {
        match &self.mode {
            RunMode::Portable { root } => Some(root.as_path()),
            RunMode::Standard => None,
        }
    }

    pub fn base_root(&self) -> &Path {
        self.portable_root().unwrap_or(&self.data_dir)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn config_file(&self) -> PathBuf {
        self.data_dir.join("config.toml")
    }

    pub fn state_file(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }

    pub fn manifests_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("manifests")
    }

    pub fn downloads_dir(&self) -> PathBuf {
        self.cache_dir().join("downloads")
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.data_dir.join("staging")
    }

    pub fn updates_dir(&self) -> PathBuf {
        self.data_dir.join("updates")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    /// Resolves the configured default root directory for app installations.
    pub fn default_install_root(&self, cfg: &DrydockConfig) -> PathBuf {
        let raw = cfg.paths.default_install_root.trim();
        let configured = if raw.is_empty() { "apps" } else { raw };
        let path = PathBuf::from(configured);
        if path.is_absolute() {
            path
        } else {
            self.base_root().join(path)
        }
    }

    /// Computes the default installation directory for an app given its `default_subdir`.
    pub fn default_app_dir(&self, cfg: &DrydockConfig, default_subdir: &str) -> Result<PathBuf, CoreError> {
        let clean = validate_rel_path(default_subdir)?;
        let mut dir = self.default_install_root(cfg);
        for seg in clean.split('/') {
            if !seg.is_empty() && seg != "." {
                dir.push(seg);
            }
        }
        Ok(dir)
    }

    pub fn to_stored_path(&self, target: &Path) -> StoredPath {
        StoredPath::from_resolved(target, self.portable_root())
    }

    pub fn resolve_stored_path(&self, stored: &StoredPath) -> PathBuf {
        stored.resolve(self.base_root())
    }

    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        for dir in [
            self.data_dir(),
            &self.manifests_cache_dir(),
            &self.downloads_dir(),
            &self.staging_dir(),
            &self.updates_dir(),
            &self.logs_dir(),
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// Returns `Some(reason)` if `target` is a protected system/Drydock directory that must
    /// never be used directly as an individual application's exclusive install directory
    /// (nor deleted recursively during uninstall).
    pub fn is_protected_dir(&self, target: &Path) -> Option<&'static str> {
        let norm = normalize_for_compare(target);
        if norm.parent().is_none() {
            return Some("不能直接安装在磁盘根目录，请指定子文件夹");
        }
        let norm_data = normalize_for_compare(self.data_dir());
        if norm == norm_data || norm.starts_with(&norm_data) || norm_data.starts_with(&norm) {
            return Some("不能安装在 Drydock 数据目录内（或覆盖数据目录）");
        }
        let norm_base = normalize_for_compare(self.base_root());
        if norm == norm_base {
            return Some("不能直接安装在 Drydock 根目录，请安装在子目录（如 apps/<应用名>）");
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            let norm_exe = normalize_for_compare(exe_dir);
            if norm == norm_exe || norm_exe.starts_with(&norm) {
                return Some("不能直接安装在 Drydock 程序所在目录，请选择独立子文件夹");
            }
        }
        None
    }

    /// Validates that installing `app_id` into `target` will not collide with Drydock's own
    /// directories nor nest inside another managed application's folder.
    pub fn validate_install_target(
        &self,
        app_id: &str,
        target: &Path,
        state: &LocalState,
    ) -> Result<(), CoreError> {
        if target.as_os_str().is_empty() {
            return Err(CoreError::InvalidInstallDir {
                target: String::new(),
                reason: "安装路径不能为空".into(),
            });
        }
        if !target.is_absolute() {
            return Err(CoreError::InvalidInstallDir {
                target: target.display().to_string(),
                reason: "安装路径必须是绝对路径".into(),
            });
        }
        if let Some(reason) = self.is_protected_dir(target) {
            return Err(CoreError::InvalidInstallDir {
                target: target.display().to_string(),
                reason: reason.into(),
            });
        }

        let norm_target = normalize_for_compare(target);
        for (other_id, entry) in &state.installed {
            if other_id == app_id {
                continue;
            }
            let other_raw = self.resolve_stored_path(&entry.install_dir);
            if self.is_protected_dir(&other_raw).is_some() {
                continue;
            }
            let other_dir = normalize_for_compare(&other_raw);
            if norm_target == other_dir
                || norm_target.starts_with(&other_dir)
                || other_dir.starts_with(&norm_target)
            {
                return Err(CoreError::InvalidInstallDir {
                    target: target.display().to_string(),
                    reason: format!(
                        "与已管理应用 `{other_id}` 的目录 `{}` 冲突或存在嵌套",
                        other_raw.display()
                    ),
                });
            }
        }
        Ok(())
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn normalize_for_compare(path: &Path) -> PathBuf {
    let lex = normalize_lexically(path);
    if cfg!(windows) {
        PathBuf::from(lex.to_string_lossy().to_ascii_lowercase())
    } else {
        lex
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use drydock_manifest::{AppKind, InstalledEntry};

    #[test]
    fn portable_mode_resolves_all_paths_under_root() {
        let root = std::env::temp_dir().join("drydock-portable-test");
        let layout = PathLayout::portable(root.clone());
        let cfg = DrydockConfig::default();

        assert_eq!(layout.config_file(), root.join("data").join("config.toml"));
        assert_eq!(layout.default_install_root(&cfg), root.join("apps"));
        assert_eq!(
            layout.default_app_dir(&cfg, "Unity/2022.3.50f1").unwrap(),
            root.join("apps").join("Unity").join("2022.3.50f1")
        );
    }

    #[test]
    fn blocks_nested_install_inside_another_managed_app() {
        let root = std::env::temp_dir().join("drydock-nesting-test");
        let layout = PathLayout::portable(root.clone());
        let mut state = LocalState::default();
        state.installed.insert(
            "existing-app".to_owned(),
            InstalledEntry {
                kind: AppKind::Portable,
                version: "1.0.0".to_owned(),
                install_dir: StoredPath::RelativeToRoot {
                    path: "apps/existing".to_owned(),
                },
                entrypoint_rel: Some("app.exe".to_owned()),
                installed_at: Utc::now(),
                source_id: None,
                modules: Default::default(),
            },
        );

        let nested = root.join("apps").join("existing").join("sub");
        let err = layout
            .validate_install_target("new-app", &nested, &state)
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidInstallDir { .. }));

        let sibling = root.join("apps").join("new-app");
        assert!(
            layout
                .validate_install_target("new-app", &sibling, &state)
                .is_ok()
        );
    }

    #[test]
    fn blocks_installing_into_protected_drydock_dirs() {
        let root = std::env::temp_dir().join("drydock-protected-test");
        let layout = PathLayout::portable(root.clone());
        let state = LocalState::default();

        // Reject portable base root directly
        assert!(layout.is_protected_dir(&root).is_some());
        assert!(layout.validate_install_target("some-app", &root, &state).is_err());

        // Reject data_dir and subdirectories inside data_dir
        assert!(layout.is_protected_dir(&root.join("data")).is_some());
        assert!(
            layout
                .is_protected_dir(&root.join("data").join("cache"))
                .is_some()
        );

        // Allow dedicated subdirectory under apps/
        assert!(
            layout
                .is_protected_dir(&root.join("apps").join("my-tool"))
                .is_none()
        );
    }
}
