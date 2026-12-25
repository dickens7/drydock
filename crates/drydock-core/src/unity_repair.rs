//! Repair omitted Unity module metadata without copying or deleting payloads.
use super::{checked_path, invalid, read_small, root_directory};
use crate::CoreError;
use crate::packager::unity_import::manifest_from_scan;
use crate::packager::{lock_package_writes, scan_unity_package};
use crate::state_store::write_atomic;
use drydock_manifest::{AppManifest, Catalog, sha256_hex, sign_bytes_base64, validate_app_id};
use std::{fs, path::PathBuf};

#[derive(Debug, Clone)]
pub struct RepairUnityRequest {
    pub repository: PathBuf,
    pub folder: String,
    pub expected_manifest_sha256: String,
    pub signing_key: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RepairUnityResult {
    pub added_modules: Vec<String>,
    pub total_modules: usize,
    pub backup_dir: Option<PathBuf>,
}

/// Rebuild missing module entries from the already-published tree. Existing module
/// rules are retained, including custom extraction paths and dependency choices.
/// All writes are metadata-only; an explicit user confirmation precedes this call.
pub fn repair_unity_publication(request: &RepairUnityRequest) -> Result<RepairUnityResult, CoreError> {
    let root = root_directory(&request.repository)?;
    validate_app_id(&request.folder)?;
    checked_path(&root, ".drydock-package.lock")?;
    let _guard = lock_package_writes(&root)?;
    let relative = format!("apps/{}/manifest.json", request.folder);
    let path = checked_path(&root, &relative)?;
    checked_path(&root, &format!("apps/{}/manifest.tmp", request.folder))?;
    let original = read_small(&path)?;
    if sha256_hex(&original) != request.expected_manifest_sha256 {
        return Err(invalid("仓库清单已变化，请刷新后重新确认识别模块。"));
    }
    let AppManifest::UnityEditor(mut manifest) = AppManifest::from_json_bytes(&original)? else {
        return Err(invalid("此操作仅适用于 Unity 编辑器清单。"));
    };
    let app_dir = checked_path(&root, &format!("apps/{}", request.folder))?;
    let scan = scan_unity_package(&app_dir)?;
    scan.ensure_publishable()?;
    if scan.version != manifest.version.to_ascii_lowercase() {
        return Err(invalid("仓库中的主安装器版本与现有清单不一致，已停止修复。"));
    }
    let catalog_path = checked_path(&root, "catalog.json")?;
    let sig_path = checked_path(&root, "catalog.json.sig")?;
    checked_path(&root, "catalog.tmp")?;
    checked_path(&root, "catalog.json.tmp")?;
    let old_catalog = read_small(&catalog_path)?;
    let mut catalog = Catalog::from_json_bytes(&old_catalog)?;
    let indices = catalog
        .apps
        .iter()
        .enumerate()
        .filter(|(_, app)| app.id == manifest.id)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    if indices.len() != 1 {
        return Err(invalid("应用不在当前索引中或 ID 重复，请检查仓库。"));
    }
    let index = indices[0];
    if !catalog.apps[index]
        .manifest
        .starts_with(&format!("apps/{}/", request.folder))
    {
        return Err(invalid("索引目录与选中应用不一致，已停止修复。"));
    }
    let old_sig = if sig_path.exists() {
        Some(read_small(&sig_path)?)
    } else {
        None
    };
    let key = request.signing_key.as_ref().map(fs::read_to_string).transpose()?;
    if let Some(signature) = &old_sig {
        let secret = key
            .as_ref()
            .ok_or_else(|| invalid("已签名仓库需要原签名私钥，不会降级索引。"))?;
        if sign_bytes_base64(secret, &old_catalog)?.trim() != String::from_utf8_lossy(signature).trim() {
            return Err(invalid("签名私钥不匹配当前仓库，或当前索引签名无效。"));
        }
    }
    let discovered = manifest_from_scan(&scan, &app_dir, manifest.changeset.clone())?;
    if manifest.base.artifact != discovered.base.artifact {
        return Err(invalid(
            "主安装器路径或校验信息与旧清单不符，不能把包内容变化当作模块修复。",
        ));
    }
    let mut added = Vec::new();
    for candidate in discovered.modules {
        let existing = manifest
            .modules
            .iter()
            .filter(|module| module.id == candidate.id)
            .collect::<Vec<_>>();
        if existing.len() > 1 {
            return Err(invalid(format!("旧清单存在重复模块：{}", candidate.id)));
        }
        if let Some(existing) = existing.first() {
            if existing.artifact != candidate.artifact {
                return Err(invalid(format!(
                    "{} 的安装包路径或校验信息已变化，已停止修复。",
                    candidate.name
                )));
            }
        } else {
            added.push(candidate.name.clone());
            manifest.modules.push(candidate);
        }
    }
    manifest.validate()?;
    manifest.resolve_module_order(&manifest.modules.iter().map(|m| m.id.clone()).collect::<Vec<_>>())?;
    if added.is_empty() {
        return Ok(RepairUnityResult {
            added_modules: added,
            total_modules: manifest.modules.len(),
            backup_dir: None,
        });
    }
    let total = manifest.modules.len();
    let bytes = serde_json::to_vec_pretty(&AppManifest::UnityEditor(manifest))?;
    let hash = sha256_hex(&bytes);
    let snapshot_rel = format!("apps/{}/manifest-{hash}.json", request.folder);
    let snapshot = checked_path(&root, &snapshot_rel)?;
    checked_path(&root, &format!("apps/{}/manifest-{hash}.tmp", request.folder))?;
    write_atomic(&snapshot, &bytes)?;
    catalog.apps[index].manifest = snapshot_rel;
    catalog.apps[index].manifest_sha256 = Some(hash);
    catalog.generated_at = chrono::Utc::now();
    catalog.validate()?;
    let next_catalog = serde_json::to_vec_pretty(&catalog)?;
    let next_sig = key
        .as_ref()
        .map(|key| sign_bytes_base64(key, &next_catalog))
        .transpose()?;
    let backups = checked_path(&root, ".drydock-trash")?;
    fs::create_dir_all(&backups)?;
    let backup = tempfile::Builder::new()
        .prefix("unity-modules-")
        .tempdir_in(&backups)?
        .keep();
    fs::write(backup.join("manifest.json"), &original)?;
    fs::write(backup.join("catalog.json"), &old_catalog)?;
    if let Some(sig) = &old_sig {
        fs::write(backup.join("catalog.json.sig"), sig)?;
    }
    fs::write(
        backup.join("operation.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "operation": "repair-unity-modules", "manifest_path": relative, "added_modules": added,
            "created_at": chrono::Utc::now(), "payloads_changed": false,
        }))?,
    )?;
    let result = (|| -> Result<(), CoreError> {
        write_atomic(&path, &bytes)?;
        if let Some(sig) = &next_sig {
            write_atomic(&sig_path, format!("{sig}\n").as_bytes())?;
        }
        write_atomic(&catalog_path, &next_catalog)?;
        Ok(())
    })();
    if let Err(error) = result {
        let restored = (|| -> Result<(), CoreError> {
            write_atomic(&path, &original)?;
            if let Some(sig) = &old_sig {
                write_atomic(&sig_path, sig)?;
            } else if next_sig.is_some() && sig_path.exists() {
                fs::remove_file(&sig_path)?;
            }
            Ok(())
        })();
        return Err(invalid(match restored {
            Ok(()) => format!("修复失败，旧元数据已恢复：{error}。备份：{}", backup.display()),
            Err(rollback) => format!(
                "修复失败：{error}；恢复失败：{rollback}。请从 {} 恢复元数据。",
                backup.display()
            ),
        }));
    }
    Ok(RepairUnityResult {
        added_modules: added,
        total_modules: total,
        backup_dir: Some(backup),
    })
}
