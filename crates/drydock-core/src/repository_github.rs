//! Shared repository management for curated GitHub Release recommendations.
use super::lock_package_writes;
use super::repository::{checked_path, invalid, read_small, root_directory};
use crate::error::CoreError;
use crate::state_store::write_atomic;
use drydock_manifest::{Catalog, GithubRecommendation, sign_bytes_base64};
use std::fs;
use std::path::Path;

/// Add/update or remove a team-curated GitHub recipe in the shared catalog.
/// expected_catalog_sha256 makes the edit compare-and-swap; signed repositories
/// require the original key and verify the existing signature before mutation.
pub fn set_github_recommendation(
    repository: &Path,
    expected_catalog_sha256: &str,
    recommendation: Option<GithubRecommendation>,
    remove_id: Option<&str>,
    signing_key: Option<&Path>,
) -> Result<String, CoreError> {
    let root = root_directory(repository)?;
    let _guard = lock_package_writes(&root)?;
    let catalog_path = checked_path(&root, "catalog.json")?;
    let original = read_small(&catalog_path)?;
    let actual_hash = drydock_manifest::sha256_hex(&original);
    if actual_hash != expected_catalog_sha256 {
        return Err(invalid(
            "共享仓库 catalog.json 已被其他管理员修改，请重新读取后再保存。",
        ));
    }
    let mut catalog = Catalog::from_json_bytes(&original)?;
    let signature_path = checked_path(&root, "catalog.json.sig")?;
    let old_signature = if signature_path.exists() {
        Some(read_small(&signature_path)?)
    } else {
        None
    };
    let secret = signing_key.map(fs::read_to_string).transpose().map_err(|error| {
        CoreError::io_path("读取仓库签名私钥", signing_key.unwrap_or(Path::new("")), error)
    })?;
    if let Some(signature) = &old_signature {
        let secret = secret
            .as_ref()
            .ok_or_else(|| invalid("仓库已签名，请提供原签名私钥。"))?;
        if sign_bytes_base64(secret, &original)?.trim() != String::from_utf8_lossy(signature).trim() {
            return Err(invalid("签名私钥不匹配当前 catalog.json，拒绝修改。"));
        }
    }
    if let Some(recommendation) = recommendation {
        recommendation.validate()?;
        catalog.github_apps.retain(|item| item.id != recommendation.id);
        catalog.github_apps.push(recommendation.clone());
        catalog.github_apps.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        if catalog.github_apps.len() > 500 {
            return Err(invalid("团队推荐最多 500 个项目。"));
        }
        catalog.generated_at = chrono::Utc::now();
        let bytes = serde_json::to_vec_pretty(&catalog)?;
        catalog.validate()?;
        let signature = secret
            .as_ref()
            .map(|key| sign_bytes_base64(key, &bytes))
            .transpose()?;
        commit_catalog_pair(
            &catalog_path,
            &signature_path,
            old_signature.as_deref(),
            signature.as_deref(),
            &bytes,
        )?;
        Ok(format!("已保存团队推荐：{}", recommendation.name))
    } else {
        let id = remove_id.ok_or_else(|| invalid("缺少要移除的团队推荐 ID。"))?;
        let before = catalog.github_apps.len();
        catalog.github_apps.retain(|item| item.id != id);
        if catalog.github_apps.len() == before {
            return Err(invalid("团队推荐不存在，可能已被其他管理员移除。"));
        }
        catalog.generated_at = chrono::Utc::now();
        let bytes = serde_json::to_vec_pretty(&catalog)?;
        catalog.validate()?;
        let signature = secret
            .as_ref()
            .map(|key| sign_bytes_base64(key, &bytes))
            .transpose()?;
        commit_catalog_pair(
            &catalog_path,
            &signature_path,
            old_signature.as_deref(),
            signature.as_deref(),
            &bytes,
        )?;
        Ok(format!("已移除团队推荐：{id}。个人订阅和已安装程序不受影响。"))
    }
}

#[cfg(test)]
#[path = "repository_github_tests.rs"]
mod tests;

pub fn catalog_fingerprint(
    repository: &Path,
) -> Result<(String, Vec<GithubRecommendation>, bool), CoreError> {
    let root = root_directory(repository)?;
    let path = checked_path(&root, "catalog.json")?;
    let bytes = read_small(&path)?;
    let catalog = Catalog::from_json_bytes(&bytes)?;
    let signed = checked_path(&root, "catalog.json.sig")?.exists();
    Ok((drydock_manifest::sha256_hex(&bytes), catalog.github_apps, signed))
}

fn commit_catalog_pair(
    catalog_path: &Path,
    signature_path: &Path,
    old_signature: Option<&[u8]>,
    new_signature: Option<&str>,
    bytes: &[u8],
) -> Result<(), CoreError> {
    if let Some(signature) = new_signature {
        write_atomic(signature_path, format!("{signature}\n").as_bytes())?;
    }
    if let Err(error) = write_atomic(catalog_path, bytes) {
        let rollback = match old_signature {
            Some(signature) => write_atomic(signature_path, signature),
            None if new_signature.is_some() => fs::remove_file(signature_path).map_err(CoreError::from),
            None => Ok(()),
        };
        if let Err(rollback_error) = rollback {
            return Err(invalid(format!(
                "catalog 写入失败：{error}；签名恢复也失败：{rollback_error}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

/// Replace shared GitHub category/team directory definitions while preserving all other catalog data.
/// Input strings use `id=name,id=name`; IDs are stable lowercase slugs.
pub fn set_github_directory(
    repository: &Path,
    expected_catalog_sha256: &str,
    categories: Vec<drydock_manifest::GithubCategory>,
    teams: Vec<drydock_manifest::GithubTeam>,
    signing_key: Option<&Path>,
) -> Result<String, CoreError> {
    let root = root_directory(repository)?;
    let _guard = lock_package_writes(&root)?;
    let catalog_path = checked_path(&root, "catalog.json")?;
    let original = read_small(&catalog_path)?;
    if drydock_manifest::sha256_hex(&original) != expected_catalog_sha256 {
        return Err(invalid(
            "共享仓库 catalog.json 已变化，请重新读取后再保存目录配置。",
        ));
    }
    let mut catalog = Catalog::from_json_bytes(&original)?;
    let signature_path = checked_path(&root, "catalog.json.sig")?;
    let old_signature = if signature_path.exists() {
        Some(read_small(&signature_path)?)
    } else {
        None
    };
    let secret = signing_key.map(fs::read_to_string).transpose().map_err(|error| {
        CoreError::io_path("读取仓库签名私钥", signing_key.unwrap_or(Path::new("")), error)
    })?;
    if let Some(signature) = &old_signature {
        let secret = secret
            .as_ref()
            .ok_or_else(|| invalid("仓库已签名，请提供原签名私钥。"))?;
        if sign_bytes_base64(secret, &original)?.trim() != String::from_utf8_lossy(signature).trim() {
            return Err(invalid("签名私钥不匹配当前 catalog.json，拒绝修改目录配置。"));
        }
    }
    catalog.github_categories = categories;
    catalog.github_teams = teams;
    let category_ids: std::collections::BTreeSet<_> = catalog
        .github_categories
        .iter()
        .map(|item| item.id.clone())
        .collect();
    let team_ids: std::collections::BTreeSet<_> =
        catalog.github_teams.iter().map(|item| item.id.clone()).collect();
    for app in &mut catalog.github_apps {
        app.team_ids.retain(|id| team_ids.contains(id));
        if !app.category.is_empty() && !category_ids.contains(&app.category) {
            app.category.clear();
        }
    }
    catalog.generated_at = chrono::Utc::now();
    catalog.validate()?;
    let bytes = serde_json::to_vec_pretty(&catalog)?;
    let signature = secret
        .as_ref()
        .map(|key| sign_bytes_base64(key, &bytes))
        .transpose()?;
    commit_catalog_pair(
        &catalog_path,
        &signature_path,
        old_signature.as_deref(),
        signature.as_deref(),
        &bytes,
    )?;
    Ok("团队分类与团队清单已保存；被移除的分组已从项目分配中解除。".into())
}
