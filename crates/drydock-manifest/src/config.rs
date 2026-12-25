use serde::{Deserialize, Serialize};

use crate::CURRENT_SCHEMA_VERSION;
use crate::error::ManifestError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    Smb,
    Http,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceConfig {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    pub url: String,
    #[serde(default = "default_priority")]
    pub priority: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

pub const BUILTIN_REPOSITORY_ID: &str = "drydock-internal-repo";
pub const BUILTIN_REPOSITORY_URL: &str = r"\\apksamba.ops.ilongyuan.cn\software\开发工具\drydock-repo";

pub fn builtin_repository_source() -> SourceConfig {
    SourceConfig {
        id: BUILTIN_REPOSITORY_ID.to_owned(),
        name: "Drydock 内部仓库".to_owned(),
        kind: SourceKind::Smb,
        url: BUILTIN_REPOSITORY_URL.to_owned(),
        priority: 5,
        enabled: true,
    }
}

fn default_priority() -> u32 {
    10
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathsConfig {
    /// Default root directory where newly installed apps and Unity editors are placed.
    /// In portable mode, relative paths resolve against the portable root.
    #[serde(default = "default_install_root")]
    pub default_install_root: String,
}

fn default_install_root() -> String {
    "apps".to_owned()
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self {
            default_install_root: default_install_root(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadsConfig {
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: usize,
}

fn default_max_concurrent() -> usize {
    2
}

impl Default for DownloadsConfig {
    fn default() -> Self {
        Self {
            max_concurrent: default_max_concurrent(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_channel")]
    pub channel: String,
    #[serde(default = "default_true")]
    pub auto_check: bool,
}

fn default_channel() -> String {
    "stable".to_owned()
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            channel: default_channel(),
            auto_check: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_quick_launch_hotkey")]
    pub quick_launch_hotkey: String,
    #[serde(default = "default_true")]
    pub index_start_menu: bool,
    /// Application library layout; defaults to cards for legacy configurations.
    #[serde(default = "default_true")]
    pub app_grid: bool,
}

fn default_quick_launch_hotkey() -> String {
    "Alt+Space".to_owned()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreference::Dark,
            close_to_tray: true,
            quick_launch_hotkey: default_quick_launch_hotkey(),
            index_start_menu: true,
            app_grid: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomLocalApp {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default = "default_custom_category")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_custom_category() -> String {
    "本地工具".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityProjectConfig {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Optional explicit Unity version override (when unset, uses `ProjectSettings/ProjectVersion.txt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_editor_version: Option<String>,
    /// Extra command-line arguments passed to `Unity.exe` (e.g. `["-buildTarget", "Android"]`).
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUnityEditor {
    pub version: String,
    pub exe_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrydockConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub paths: PathsConfig,
    #[serde(default)]
    pub downloads: DownloadsConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
    #[serde(default)]
    pub custom_apps: Vec<CustomLocalApp>,
    #[serde(default)]
    pub hidden_start_menu_ids: Vec<String>,
    #[serde(default)]
    pub pinned_quick_keys: Vec<String>,
    #[serde(default)]
    pub unity_projects: Vec<UnityProjectConfig>,
    #[serde(default)]
    pub external_unity_editors: Vec<ExternalUnityEditor>,
}

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

impl Default for DrydockConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            paths: PathsConfig::default(),
            downloads: DownloadsConfig::default(),
            update: UpdateConfig::default(),
            ui: UiConfig::default(),
            sources: vec![builtin_repository_source()],
            custom_apps: Vec::new(),
            hidden_start_menu_ids: Vec::new(),
            pinned_quick_keys: Vec::new(),
            unity_projects: Vec::new(),
            external_unity_editors: Vec::new(),
        }
    }
}

impl DrydockConfig {
    pub fn from_toml_str(text: &str) -> Result<Self, ManifestError> {
        let mut cfg: Self = toml::from_str(text)?;
        cfg.downloads.max_concurrent = cfg.downloads.max_concurrent.clamp(1, 4);
        Ok(cfg)
    }

    pub fn to_toml_string(&self) -> Result<String, ManifestError> {
        toml::to_string_pretty(self).map_err(|e| ManifestError::Validation(e.to_string()))
    }
}

#[cfg(test)]
mod layout_preference_tests {
    use super::DrydockConfig;

    #[test]
    fn legacy_config_defaults_to_cards_and_list_preference_roundtrips() {
        let legacy = DrydockConfig::from_toml_str("schema_version = 1\n[ui]\ntheme = \"dark\"\n").unwrap();
        assert!(legacy.ui.app_grid);
        let mut list = legacy;
        list.ui.app_grid = false;
        let saved = list.to_toml_string().unwrap();
        assert!(!DrydockConfig::from_toml_str(&saved).unwrap().ui.app_grid);
    }
}
