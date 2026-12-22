use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::ManifestError;
use crate::path::{validate_app_id, validate_rel_path, validate_sha256_hex};
use crate::{CURRENT_SCHEMA_VERSION, MAX_MANIFEST_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppKind {
    UnityEditor,
    Portable,
    Installer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherPointer {
    pub manifest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogAppSummary {
    pub id: String,
    pub name: String,
    pub kind: AppKind,
    #[serde(default = "default_category")]
    pub category: String,
    pub latest_version: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub manifest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_sha256: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_category() -> String {
    "Tools".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema_version: u32,
    pub repo_name: String,
    pub generated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<LauncherPointer>,
    #[serde(default)]
    pub apps: Vec<CatalogAppSummary>,
}

impl Catalog {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                actual: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let catalog: Self = serde_json::from_slice(bytes)?;
        catalog.validate()?;
        Ok(catalog)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version == 0 || self.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: self.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
        if let Some(launcher) = &self.launcher {
            validate_rel_path(&launcher.manifest)?;
            if let Some(sig) = &launcher.signature {
                validate_rel_path(sig)?;
            }
            if let Some(sha) = &launcher.sha256 {
                validate_sha256_hex(sha)?;
            }
        }
        for app in &self.apps {
            validate_app_id(&app.id)?;
            validate_rel_path(&app.manifest)?;
            if let Some(sha) = &app.manifest_sha256 {
                validate_sha256_hex(sha)?;
            }
        }
        Ok(())
    }
}
