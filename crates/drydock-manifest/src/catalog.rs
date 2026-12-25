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

/// A repository-curated GitHub project recipe. It is metadata only: clients still
/// fetch the public Release, verify the selected asset digest, and require user trust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubCategory {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubTeam {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub category_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRecommendation {
    pub id: String,
    pub name: String,
    /// Canonical owner/repository slug.
    pub repository: String,
    #[serde(default = "default_github_channel")]
    pub channel: String,
    pub asset_pattern: String,
    pub install_mode: String,
    #[serde(default)]
    pub entrypoint: String,
    #[serde(default)]
    pub strip_components: usize,
    #[serde(default)]
    pub keep_paths: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default = "default_recommendation_policy")]
    pub policy: String,
    #[serde(default)]
    pub team_ids: Vec<String>,
    #[serde(default)]
    pub minimum_version: Option<String>,
    #[serde(default)]
    pub recommended_version: Option<String>,
}
fn default_github_channel() -> String {
    "stable".into()
}
fn default_recommendation_policy() -> String {
    "recommended".into()
}
fn valid_directory_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

impl GithubRecommendation {
    pub fn validate(&self) -> Result<(), ManifestError> {
        let invalid = || ManifestError::Validation(format!("GitHub 推荐项目配置无效：{}", self.id));
        validate_app_id(&self.id)?;
        if self.name.trim().is_empty()
            || self.name.len() > 120
            || self.repository.len() > 170
            || self.asset_pattern.is_empty()
            || self.asset_pattern.len() > 255
            || self.asset_pattern.contains(['/', '\\'])
            || self.strip_components > 8
            || !matches!(self.channel.as_str(), "stable" | "preview")
            || !matches!(
                self.install_mode.as_str(),
                "portable-zip" | "standalone-exe" | "exe-installer" | "msi-installer"
            )
            || !matches!(self.policy.as_str(), "required" | "recommended" | "optional")
            || self.category.len() > 80
            || self.description.len() > 500
        {
            return Err(invalid());
        }
        let parts: Vec<_> = self.repository.split('/').collect();
        if parts.len() != 2
            || parts.iter().any(|part| {
                part.is_empty()
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            })
        {
            return Err(invalid());
        }
        if matches!(self.install_mode.as_str(), "portable-zip" | "standalone-exe") {
            let path = validate_rel_path(&self.entrypoint)?;
            if path == "." || !path.to_ascii_lowercase().ends_with(".exe") {
                return Err(invalid());
            }
        }
        for path in &self.keep_paths {
            if validate_rel_path(path)? == "." {
                return Err(invalid());
            }
        }
        if self.team_ids.len() > 100 || self.team_ids.iter().any(|id| !valid_directory_id(id)) {
            return Err(invalid());
        }
        for version in [&self.minimum_version, &self.recommended_version]
            .into_iter()
            .flatten()
        {
            if version.trim().is_empty() || version.len() > 100 || version.chars().any(char::is_control) {
                return Err(invalid());
            }
        }
        Ok(())
    }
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

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema_version: u32,
    pub repo_name: String,
    pub generated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<LauncherPointer>,
    #[serde(default)]
    pub apps: Vec<CatalogAppSummary>,
    /// Shared, centrally maintained GitHub project recommendations.
    /// Personal subscriptions remain in the user's local data directory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_apps: Vec<GithubRecommendation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_categories: Vec<GithubCategory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_teams: Vec<GithubTeam>,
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
        if self.github_apps.len() > 500 {
            return Err(ManifestError::Validation("GitHub 推荐项目不能超过 500 个".into()));
        }
        let mut category_ids = std::collections::BTreeSet::new();
        for category in &self.github_categories {
            if !valid_directory_id(&category.id)
                || category.name.trim().is_empty()
                || category.name.len() > 80
                || !category_ids.insert(&category.id)
            {
                return Err(ManifestError::Validation(format!(
                    "GitHub 分类无效或重复：{}",
                    category.id
                )));
            }
        }
        let mut team_ids = std::collections::BTreeSet::new();
        for team in &self.github_teams {
            if !valid_directory_id(&team.id)
                || team.name.trim().is_empty()
                || team.name.len() > 100
                || !team_ids.insert(&team.id)
                || team.category_ids.iter().any(|id| !category_ids.contains(id))
            {
                return Err(ManifestError::Validation(format!(
                    "GitHub 团队无效、重复或引用了未知分类：{}",
                    team.id
                )));
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for app in &self.github_apps {
            app.validate()?;
            if !ids.insert(&app.id) {
                return Err(ManifestError::Validation(format!(
                    "重复的 GitHub 推荐项目 ID：{}",
                    app.id
                )));
            }
            if app.team_ids.iter().any(|id| !team_ids.contains(id)) {
                return Err(ManifestError::Validation(format!(
                    "GitHub 项目 {} 引用了未知团队",
                    app.id
                )));
            }
            if !app.category.is_empty()
                && !self.github_categories.is_empty()
                && !self
                    .github_categories
                    .iter()
                    .any(|category| category.id == app.category)
            {
                return Err(ManifestError::Validation(format!(
                    "GitHub 项目 {} 引用了未知分类 {}",
                    app.id, app.category
                )));
            }
        }
        Ok(())
    }
}
