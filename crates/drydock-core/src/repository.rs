//! Repository inventory and reversible unpublishing. Payloads are never deleted:
//! older catalog snapshots and in-flight clients may still reference them.
use std::fs;
use std::path::{Path, PathBuf};

use drydock_manifest::{
    AppKind, AppManifest, Catalog, MAX_MANIFEST_BYTES, sha256_hex, sign_bytes_base64, validate_app_id,
};
use tempfile::Builder;

use super::{lock_package_writes, reject_link};
use crate::error::CoreError;
use crate::state_store::write_atomic;

#[path = "unity_repair.rs"]
mod unity_repair;
pub use unity_repair::{RepairUnityRequest, RepairUnityResult, repair_unity_publication};

#[derive(Debug, Clone)]
pub struct RepositoryApp {
    pub folder: String,
    pub id: String,
    pub name: String,
    pub kind: AppKind,
    pub versions: Vec<String>,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone)]
pub struct RepositoryInventory {
    pub root: PathBuf,
    pub apps: Vec<RepositoryApp>,
    pub signed: bool,
    pub github_apps: Vec<drydock_manifest::GithubRecommendation>,
    pub github_categories: Vec<drydock_manifest::GithubCategory>,
    pub github_teams: Vec<drydock_manifest::GithubTeam>,
    pub catalog_sha256: String,
}

#[derive(Debug, Clone)]
pub struct RemovePublishedRequest {
    pub repository: PathBuf,
    pub folder: String,
    pub expected_manifest_sha256: String,
    /// None removes the application; the last remaining version also unpublishes it.
    pub version: Option<String>,
    pub signing_key: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RemovePublishedResult {
    pub backup_dir: PathBuf,
    pub app_removed: bool,
    pub remaining_versions: usize,
}

pub(super) fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InstallFailed(message.into())
}

pub(super) fn root_directory(path: &Path) -> Result<PathBuf, CoreError> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(invalid("请选择本地或 SMB 仓库的绝对路径；HTTP 仓库只读。"));
    }
    let root = path
        .canonicalize()
        .map_err(|e| CoreError::io_path("读取仓库目录", path, e))?;
    let meta = fs::symlink_metadata(path)?;
    reject_link(path, &meta)?;
    if !meta.is_dir() || root.parent().is_none() {
        return Err(invalid("请选择独立仓库目录，不可使用磁盘根目录。"));
    }
    Ok(root)
}

pub(super) fn checked_path(root: &Path, relative: &str) -> Result<PathBuf, CoreError> {
    let relative = drydock_manifest::validate_rel_path(relative)?;
    let mut path = root.to_owned();
    for part in relative.split('/') {
        path.push(part);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            reject_link(&path, &meta)?;
        }
    }
    Ok(path)
}

pub(super) fn read_small(path: &Path) -> Result<Vec<u8>, CoreError> {
    let metadata = fs::symlink_metadata(path)?;
    reject_link(path, &metadata)?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES as u64 {
        return Err(invalid(format!(
            "清单必须为不超过 1 MiB 的普通文件：{}",
            path.display()
        )));
    }
    fs::read(path).map_err(|e| CoreError::io_path("读取仓库清单", path, e))
}

fn versions(manifest: &AppManifest) -> Vec<String> {
    match manifest {
        AppManifest::Portable(m) => m.releases.iter().map(|release| release.version.clone()).collect(),
        _ => vec![manifest.latest_version().to_owned()],
    }
}

pub fn inspect_repository(path: &Path) -> Result<RepositoryInventory, CoreError> {
    let root = root_directory(path)?;
    let apps_dir = checked_path(&root, "apps")?;
    let mut apps = Vec::new();
    if apps_dir.is_dir() {
        for entry in fs::read_dir(apps_dir)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            reject_link(&entry.path(), &meta)?;
            if !meta.is_dir() {
                continue;
            }
            let folder = entry.file_name().to_string_lossy().into_owned();
            validate_app_id(&folder)?;
            let path = checked_path(&root, &format!("apps/{folder}/manifest.json"))?;
            if !path.exists() {
                continue;
            }
            let bytes = read_small(&path)?;
            let manifest = AppManifest::from_json_bytes(&bytes)?;
            apps.push(RepositoryApp {
                folder,
                id: manifest.id().to_owned(),
                name: manifest.name().to_owned(),
                kind: match manifest {
                    AppManifest::Portable(_) => AppKind::Portable,
                    AppManifest::UnityEditor(_) => AppKind::UnityEditor,
                    AppManifest::Installer(_) => AppKind::Installer,
                },
                versions: versions(&manifest),
                manifest_sha256: sha256_hex(&bytes),
            });
        }
    }
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
    let catalog_path = checked_path(&root, "catalog.json")?;
    let catalog_bytes = read_small(&catalog_path)?;
    let catalog = Catalog::from_json_bytes(&catalog_bytes)?;
    let signed = checked_path(&root, "catalog.json.sig")?.exists();
    Ok(RepositoryInventory {
        root,
        apps,
        signed,
        github_apps: catalog.github_apps,
        github_categories: catalog.github_categories,
        github_teams: catalog.github_teams,
        catalog_sha256: sha256_hex(&catalog_bytes),
    })
}

/// Writes only publishing metadata under the same lock as packaging. Stale UI
/// selections, signed repositories without the original key, and linked paths fail closed.
pub fn remove_published(request: &RemovePublishedRequest) -> Result<RemovePublishedResult, CoreError> {
    let root = root_directory(&request.repository)?;
    validate_app_id(&request.folder)?;
    checked_path(&root, ".drydock-package.lock")?;
    let _guard = lock_package_writes(&root)?;
    let relative = format!("apps/{}/manifest.json", request.folder);
    let manifest_path = checked_path(&root, &relative)?;
    checked_path(&root, &format!("apps/{}/manifest.tmp", request.folder))?;
    let original = read_small(&manifest_path)?;
    if sha256_hex(&original) != request.expected_manifest_sha256 {
        return Err(invalid("仓库内容已变化，请重新读取应用与版本后确认移除。"));
    }
    let mut manifest = AppManifest::from_json_bytes(&original)?;
    let current_versions = versions(&manifest);
    if let Some(version) = &request.version
        && !current_versions.contains(version)
    {
        return Err(invalid("指定版本已不存在，请刷新仓库。"));
    }
    let app_removed = request.version.is_none()
        || current_versions
            .iter()
            .all(|version| Some(version) == request.version.as_ref());
    if !app_removed && let AppManifest::Portable(portable) = &mut manifest {
        portable
            .releases
            .retain(|release| Some(&release.version) != request.version.as_ref());
    }
    if !app_removed {
        manifest.validate()?;
    }
    let catalog_path = checked_path(&root, "catalog.json")?;
    checked_path(&root, "catalog.tmp")?;
    let catalog_original = read_small(&catalog_path)?;
    let mut catalog = Catalog::from_json_bytes(&catalog_original)?;
    let matches: Vec<_> = catalog
        .apps
        .iter()
        .filter(|entry| entry.id == manifest.id())
        .collect();
    if matches.len() != 1 {
        return Err(invalid("应用不在当前索引中或 ID 重复，请先重建仓库索引。"));
    }
    let expected_prefix = format!("apps/{}/", request.folder);
    if !matches[0].manifest.starts_with(&expected_prefix) {
        return Err(invalid("索引中的应用目录与选中目录不一致，已停止操作。"));
    }
    let sig_path = checked_path(&root, "catalog.json.sig")?;
    checked_path(&root, "catalog.json.tmp")?;
    let old_signature = if sig_path.exists() {
        Some(read_small(&sig_path)?)
    } else {
        None
    };
    let secret = request.signing_key.as_ref().map(fs::read_to_string).transpose()?;
    if let Some(signature) = &old_signature {
        let secret = secret
            .as_ref()
            .ok_or_else(|| invalid("此仓库已签名。请提供原签名私钥后再移除，不会降级为无签名索引。"))?;
        // Ed25519 is deterministic: the original key must reproduce the current
        // signature, avoiding accidental replacement with an unrelated trust root.
        if sign_bytes_base64(secret, &catalog_original)?.trim() != String::from_utf8_lossy(signature).trim() {
            return Err(invalid("签名私钥不匹配当前仓库，或现有索引签名无效。"));
        }
    }
    let next_manifest = if app_removed {
        None
    } else {
        Some(serde_json::to_vec_pretty(&manifest)?)
    };
    if let Some(bytes) = &next_manifest {
        let hash = sha256_hex(bytes);
        let snapshot_rel = format!("apps/{}/manifest-{hash}.json", request.folder);
        let snapshot = checked_path(&root, &snapshot_rel)?;
        checked_path(&root, &format!("apps/{}/manifest-{hash}.tmp", request.folder))?;
        write_atomic(&snapshot, bytes)?;
        for entry in &mut catalog.apps {
            if entry.id == manifest.id() {
                entry.latest_version = manifest.latest_version().to_owned();
                entry.manifest = snapshot_rel.clone();
                entry.manifest_sha256 = Some(hash.clone());
            }
        }
    } else {
        catalog.apps.retain(|entry| entry.id != manifest.id());
    }
    catalog.generated_at = chrono::Utc::now();
    catalog.validate()?;
    let next_catalog = serde_json::to_vec_pretty(&catalog)?;
    let next_signature = secret
        .as_ref()
        .map(|key| sign_bytes_base64(key, &next_catalog))
        .transpose()?;
    let trash = checked_path(&root, ".drydock-trash")?;
    fs::create_dir_all(&trash)?;
    let backup = Builder::new().prefix("unpublish-").tempdir_in(&trash)?.keep();
    fs::write(backup.join("manifest.json"), &original)?;
    fs::write(backup.join("catalog.json"), &catalog_original)?;
    if let Some(signature) = &old_signature {
        fs::write(backup.join("catalog.json.sig"), signature)?;
    }
    fs::write(
        backup.join("operation.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "app_id": manifest.id(), "manifest_path": relative, "removed_version": request.version,
            "application_removed": app_removed, "created_at": chrono::Utc::now(), "payloads_retained": true
        }))?,
    )?;
    let result = (|| -> Result<(), CoreError> {
        if let Some(bytes) = &next_manifest {
            write_atomic(&manifest_path, bytes)?;
        } else {
            fs::remove_file(&manifest_path)?;
        }
        if let Some(signature) = &next_signature {
            write_atomic(&sig_path, format!("{signature}\n").as_bytes())?;
        }
        write_atomic(&catalog_path, &next_catalog)?;
        Ok(())
    })();
    if let Err(error) = result {
        let rollback = (|| -> Result<(), CoreError> {
            write_atomic(&manifest_path, &original)?;
            if let Some(signature) = &old_signature {
                write_atomic(&sig_path, signature)?;
            } else if next_signature.is_some() && sig_path.exists() {
                fs::remove_file(&sig_path)?;
            }
            // The catalog is committed last. If that write failed its original
            // bytes are still intact, so avoid retrying a deliberately blocked path.
            Ok(())
        })();
        return Err(invalid(match rollback {
            Ok(()) => format!("移除失败，原发布清单已恢复：{error}。备份：{}", backup.display()),
            Err(restore) => format!(
                "移除失败：{error}；恢复也失败：{restore}。请从 {} 恢复元数据。",
                backup.display()
            ),
        }));
    }
    Ok(RemovePublishedResult {
        backup_dir: backup,
        app_removed,
        remaining_versions: if app_removed { 0 } else { versions(&manifest).len() },
    })
}

#[cfg(test)]
#[path = "repository_tests.rs"]
mod tests;
