use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::CURRENT_SCHEMA_VERSION;
use crate::catalog::AppKind;
use crate::error::ManifestError;

/// Installation directory stored in `state.json`.
/// Portable installations store paths under the portable root as `RelativeToRoot`
/// so moving the entire portable folder keeps every launch path intact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredPath {
    RelativeToRoot { path: String },
    Absolute { path: String },
}

impl StoredPath {
    pub fn from_resolved(target: &Path, portable_root: Option<&Path>) -> Self {
        if let Some(root) = portable_root
            && let Ok(rel) = target.strip_prefix(root)
        {
            let normalized = rel.to_string_lossy().replace('\\', "/");
            return Self::RelativeToRoot { path: normalized };
        }
        Self::Absolute {
            path: target.to_string_lossy().into_owned(),
        }
    }

    pub fn resolve(&self, base_root: &Path) -> PathBuf {
        match self {
            Self::RelativeToRoot { path } => base_root.join(path),
            Self::Absolute { path } => PathBuf::from(path),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModuleRecord {
    pub method: String,
    pub sha256: String,
    pub installed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_to: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEntry {
    pub kind: AppKind,
    pub version: String,
    pub install_dir: StoredPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint_rel: Option<String>,
    pub installed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub modules: BTreeMap<String, InstalledModuleRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRecord {
    pub last_launched_at: DateTime<Utc>,
    #[serde(default)]
    pub launch_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalState {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub installed: BTreeMap<String, InstalledEntry>,
    #[serde(default)]
    pub launch_history: BTreeMap<String, LaunchRecord>,
}

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

impl Default for LocalState {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            installed: BTreeMap::new(),
            launch_history: BTreeMap::new(),
        }
    }
}

impl LocalState {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        let state: Self = serde_json::from_slice(bytes)?;
        if state.schema_version == 0 || state.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: state.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
        Ok(state)
    }
}

/// Unity Hub compatible `modules.json` entry written beside an installed Unity Editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityHubModuleEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub selected: bool,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_path_uses_relative_inside_portable_root() {
        let base = std::env::temp_dir();
        let root = base.join("portable-drydock");
        let inside = root.join("apps").join("Unity").join("2022.3.50f1");
        let outside = base.join("other-custom-tool");

        let stored_in = StoredPath::from_resolved(&inside, Some(&root));
        assert_eq!(
            stored_in,
            StoredPath::RelativeToRoot {
                path: "apps/Unity/2022.3.50f1".to_owned()
            }
        );
        let moved = base.join("moved-drydock");
        assert_eq!(stored_in.resolve(&moved), moved.join("apps/Unity/2022.3.50f1"));

        let stored_out = StoredPath::from_resolved(&outside, Some(&root));
        assert_eq!(
            stored_out,
            StoredPath::Absolute {
                path: outside.to_string_lossy().into_owned()
            }
        );
    }
}
