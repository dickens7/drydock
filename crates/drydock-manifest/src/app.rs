use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::ManifestError;
use crate::path::{validate_app_id, validate_rel_path, validate_sha256_hex};
use crate::{CURRENT_SCHEMA_VERSION, MAX_MANIFEST_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactFormat {
    Exe,
    Msi,
    Zip,
    #[serde(rename = "tar.zst")]
    TarZst,
    #[serde(rename = "7z")]
    SevenZ,
    RawExe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub format: ArtifactFormat,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncompressed_size: Option<u64>,
    pub sha256: String,
}

impl Artifact {
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.url.trim().is_empty() {
            return Err(ManifestError::Validation("artifact.url cannot be empty".into()));
        }
        validate_sha256_hex(&self.sha256)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "kebab-case")]
pub enum UnityInstallSpec {
    NsisInstaller {
        #[serde(default = "default_true")]
        requires_elevation: bool,
        #[serde(default = "default_nsis_silent_args")]
        silent_args: Vec<String>,
        #[serde(default = "default_nsis_dir_prefix")]
        dir_flag_prefix: String,
        #[serde(default = "default_zero_exit_codes")]
        success_exit_codes: Vec<i32>,
    },
    Archive {
        #[serde(default = "default_dot")]
        extract_to: String,
        #[serde(default)]
        strip_components: usize,
    },
}

fn default_true() -> bool {
    true
}

fn default_nsis_silent_args() -> Vec<String> {
    vec!["/S".to_owned()]
}

fn default_nsis_dir_prefix() -> String {
    "/D=".to_owned()
}

fn default_zero_exit_codes() -> Vec<i32> {
    vec![0]
}

fn default_dot() -> String {
    ".".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityBasePackage {
    pub artifact: Artifact,
    pub install: UnityInstallSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityModule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub default_selected: bool,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub prerequisites: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unity_hub_id: Option<String>,
    pub artifact: Artifact,
    pub install: UnityInstallSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityEditorManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changeset: Option<String>,
    pub default_subdir: String,
    #[serde(default = "default_true")]
    pub allow_custom_dir: bool,
    pub entrypoint: String,
    pub base: UnityBasePackage,
    #[serde(default)]
    pub modules: Vec<UnityModule>,
}

impl UnityEditorManifest {
    /// Expands a set of selected module IDs to include all transitive `depends_on` modules,
    /// ordered topologically (dependencies before dependents).
    pub fn resolve_module_order<'a>(
        &'a self,
        selected_ids: &[String],
    ) -> Result<Vec<&'a UnityModule>, ManifestError> {
        let mut by_id: BTreeMap<&str, &UnityModule> = BTreeMap::new();
        for m in &self.modules {
            by_id.insert(m.id.as_str(), m);
        }

        let mut visiting = Vec::<&str>::new();
        let mut visited = Vec::<&str>::new();
        let mut ordered = Vec::<&UnityModule>::new();

        fn dfs<'a>(
            id: &str,
            by_id: &BTreeMap<&'a str, &'a UnityModule>,
            visiting: &mut Vec<&'a str>,
            visited: &mut Vec<&'a str>,
            ordered: &mut Vec<&'a UnityModule>,
        ) -> Result<(), ManifestError> {
            let Some((&key, &module)) = by_id.get_key_value(id) else {
                return Err(ManifestError::Validation(format!("unknown Unity module `{id}`")));
            };
            if visited.contains(&key) {
                return Ok(());
            }
            if visiting.contains(&key) {
                return Err(ManifestError::Validation(format!(
                    "cyclic Unity module dependency involving `{id}`"
                )));
            }
            visiting.push(key);
            for dep in &module.depends_on {
                dfs(dep, by_id, visiting, visited, ordered)?;
            }
            visiting.pop();
            visited.push(key);
            ordered.push(module);
            Ok(())
        }

        for id in selected_ids {
            dfs(id, &by_id, &mut visiting, &mut visited, &mut ordered)?;
        }
        Ok(ordered)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_schema(self.schema_version)?;
        validate_app_id(&self.id)?;
        validate_rel_path(&self.default_subdir)?;
        validate_rel_path(&self.entrypoint)?;
        self.base.artifact.validate()?;
        for m in &self.modules {
            validate_app_id(&m.id)?;
            m.artifact.validate()?;
            if let UnityInstallSpec::Archive { extract_to, .. } = &m.install {
                validate_rel_path(extract_to)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableRelease {
    pub version: String,
    pub published_at: DateTime<Utc>,
    #[serde(default)]
    pub release_notes: String,
    pub artifact: Artifact,
    #[serde(default)]
    pub strip_components: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub default_subdir: String,
    #[serde(default = "default_true")]
    pub allow_custom_dir: bool,
    pub entrypoint: String,
    #[serde(default)]
    pub default_args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub keep_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub create_desktop_shortcut: bool,
    #[serde(default)]
    pub create_start_menu_shortcut: bool,
    pub releases: Vec<PortableRelease>,
}

impl PortableManifest {
    pub fn latest_release(&self) -> Option<&PortableRelease> {
        self.releases.first()
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_schema(self.schema_version)?;
        validate_app_id(&self.id)?;
        validate_rel_path(&self.default_subdir)?;
        validate_rel_path(&self.entrypoint)?;
        for p in &self.keep_paths {
            validate_rel_path(p)?;
        }
        if self.releases.is_empty() {
            return Err(ManifestError::Validation(
                "portable manifest must list at least one release".into(),
            ));
        }
        for rel in &self.releases {
            rel.artifact.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DetectRule {
    FileExists {
        path: String,
    },
    Registry {
        hive: String,
        subkey: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_name: Option<String>,
    },
    Vswhere {
        requires_component: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_version: Option<String>,
    },
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeInstallSpec {
    pub artifact: Artifact,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_zero_exit_codes")]
    pub success_exit_codes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallerManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub allow_custom_dir: bool,
    #[serde(default = "default_true")]
    pub requires_elevation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detect: Option<DetectRule>,
    pub install: NativeInstallSpec,
}

impl InstallerManifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_schema(self.schema_version)?;
        validate_app_id(&self.id)?;
        self.install.artifact.validate()?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AppManifest {
    UnityEditor(UnityEditorManifest),
    Portable(PortableManifest),
    Installer(InstallerManifest),
}

impl AppManifest {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                actual: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let manifest: Self = serde_json::from_slice(bytes)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        match self {
            Self::UnityEditor(m) => m.validate(),
            Self::Portable(m) => m.validate(),
            Self::Installer(m) => m.validate(),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::UnityEditor(m) => &m.id,
            Self::Portable(m) => &m.id,
            Self::Installer(m) => &m.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::UnityEditor(m) => &m.name,
            Self::Portable(m) => &m.name,
            Self::Installer(m) => &m.name,
        }
    }

    pub fn latest_version(&self) -> &str {
        match self {
            Self::UnityEditor(m) => &m.version,
            Self::Portable(m) => m.latest_release().map(|r| r.version.as_str()).unwrap_or("0.0.0"),
            Self::Installer(m) => &m.version,
        }
    }
}

fn validate_schema(version: u32) -> Result<(), ManifestError> {
    if version == 0 || version > CURRENT_SCHEMA_VERSION {
        return Err(ManifestError::UnsupportedSchemaVersion {
            found: version,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMMY_SHA: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn parses_raw_exe_portable_manifest() {
        let json = format!(
            r#"{{
              "schema_version": 1,
              "id": "shader-checker",
              "name": "Shader Checker",
              "kind": "portable",
              "default_subdir": "Tools/shader-checker",
              "allow_custom_dir": true,
              "entrypoint": "ShaderChecker.exe",
              "releases": [
                {{
                  "version": "0.8.0",
                  "published_at": "2026-12-21T08:00:00Z",
                  "artifact": {{
                    "url": "shader-checker-0.8.0.exe",
                    "format": "raw-exe",
                    "size": 8912896,
                    "sha256": "{DUMMY_SHA}"
                  }}
                }}
              ]
            }}"#
        );

        let parsed = AppManifest::from_json_bytes(json.as_bytes()).unwrap();
        match parsed {
            AppManifest::Portable(p) => {
                assert_eq!(p.id, "shader-checker");
                assert_eq!(
                    p.latest_release().unwrap().artifact.format,
                    ArtifactFormat::RawExe
                );
            }
            _ => panic!("expected portable manifest"),
        }
    }

    #[test]
    fn resolves_unity_module_dependencies_topologically() {
        let json = format!(
            r#"{{
              "schema_version": 1,
              "id": "unity-2022.3.50f1",
              "name": "Unity 2022.3.50f1 LTS",
              "kind": "unity-editor",
              "version": "2022.3.50f1",
              "default_subdir": "Unity/2022.3.50f1",
              "entrypoint": "Editor/Unity.exe",
              "base": {{
                "artifact": {{ "url": "UnitySetup64.exe", "format": "exe", "size": 100, "sha256": "{DUMMY_SHA}" }},
                "install": {{ "method": "nsis-installer" }}
              }},
              "modules": [
                {{
                  "id": "android-ndk",
                  "name": "Android NDK",
                  "depends_on": ["android"],
                  "artifact": {{ "url": "ndk.zip", "format": "zip", "size": 50, "sha256": "{DUMMY_SHA}" }},
                  "install": {{ "method": "archive", "extract_to": "Editor/Data/PlaybackEngines/AndroidPlayer/NDK", "strip_components": 1 }}
                }},
                {{
                  "id": "android",
                  "name": "Android Build Support",
                  "artifact": {{ "url": "UnitySetup-Android.exe", "format": "exe", "size": 50, "sha256": "{DUMMY_SHA}" }},
                  "install": {{ "method": "nsis-installer" }}
                }}
              ]
            }}"#
        );

        let AppManifest::UnityEditor(unity) = AppManifest::from_json_bytes(json.as_bytes()).unwrap() else {
            panic!("expected unity-editor manifest");
        };
        let ordered = unity.resolve_module_order(&["android-ndk".to_owned()]).unwrap();
        let ids: Vec<&str> = ordered.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["android", "android-ndk"]);
    }
}
