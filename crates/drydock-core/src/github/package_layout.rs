//! Repair a ZIP recipe by inspecting the already downloaded, digest-verified file.
//! No network request, subscription write, extraction or executable launch is performed.
use super::{GithubAsset, GithubInstallMode, GithubRecipe, GithubRelease, invalid, select_asset};
use crate::{
    CoreError,
    archive_layout::{ZipLayout, inspect_zip_layout},
};
use drydock_win::held_file::HeldFile;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct CachedZipInspection {
    pub repository: String,
    pub release_id: u64,
    pub asset_id: u64,
    pub asset_name: String,
    pub sha256: String,
    pub layout: ZipLayout,
}

/// Only the missing/wrong executable is ignored while discovering its actual name.
/// The provisional name is NEVER persisted or sent to the installation pipeline.
pub fn select_zip_for_inspection<'a>(
    recipe: &GithubRecipe,
    release: &'a GithubRelease,
) -> Result<&'a GithubAsset, CoreError> {
    if recipe.mode != GithubInstallMode::PortableZip {
        return Err(invalid("仅绿色 ZIP 支持读取包内启动文件。"));
    }
    let mut selection = recipe.clone();
    selection.entrypoint = "__layout_inspection_only__.exe".into();
    select_asset(&selection, release)
}

impl CachedZipInspection {
    pub fn matches(&self, recipe: &GithubRecipe, release: &GithubRelease) -> bool {
        self.repository == recipe.repository.slug()
            && self.release_id == release.id
            && select_zip_for_inspection(recipe, release).is_ok_and(|asset| {
                self.asset_id == asset.id
                    && self.asset_name == asset.name
                    && asset.sha256().as_deref() == Some(self.sha256.as_str())
            })
    }
}

pub fn inspect_cached_github_zip(
    downloads: &Path,
    recipe: &GithubRecipe,
    release: &GithubRelease,
) -> Result<CachedZipInspection, CoreError> {
    let asset = select_zip_for_inspection(recipe, release)?;
    let sha256 = asset.sha256().ok_or_else(|| invalid("资产缺少 SHA-256。"))?;
    let path = downloads.join(format!("{sha256}.zip"));
    if !path.is_file() {
        return Err(invalid(
            "没有找到这个 Release 的已下载 ZIP。该按钮仅检查缓存，不会下载或安装。请确认当前编辑的是刚才安装失败的版本；不要先切换到新的 Release。",
        ));
    }
    if std::fs::metadata(&path)?.len() != asset.size {
        return Err(invalid(
            "已下载 ZIP 的大小与当前 Release 不一致，不能使用其文件列表。",
        ));
    }
    let held = HeldFile::open_and_verify(&path, &sha256)?;
    let layout = inspect_zip_layout(held.path())?;
    Ok(CachedZipInspection {
        repository: recipe.repository.slug(),
        release_id: release.id,
        asset_id: asset.id,
        asset_name: asset.name.clone(),
        sha256,
        layout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    fn fixture(root: &Path) -> (GithubRecipe, GithubRelease) {
        let path = root.join("fixture.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file(
            "release/ActualClient.exe",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"fixture executable; never run").unwrap();
        zip.finish().unwrap();
        let digest = crate::archive::compute_file_sha256(&path).unwrap();
        let size = fs::metadata(&path).unwrap().len();
        fs::rename(path, root.join(format!("{digest}.zip"))).unwrap();
        let recipe = GithubRecipe {
            repository: super::super::GithubRepository::parse("example/client").unwrap(),
            name: "Client".into(),
            channel: super::super::GithubChannel::Stable,
            asset_pattern: "client-windows-x64.zip".into(),
            mode: GithubInstallMode::PortableZip,
            entrypoint: "client-windows-x64.exe".into(),
            strip_components: 0,
            keep_paths: vec![],
            minimum_version: None,
            recommended_version: None,
        };
        let release = GithubRelease {
            id: 11,
            tag_name: "v1.0.0".into(),
            name: None,
            body: None,
            draft: false,
            prerelease: false,
            published_at: Some(chrono::Utc::now()),
            assets: vec![GithubAsset {
                id: 12,
                name: "client-windows-x64.zip".into(),
                size,
                browser_download_url:
                    "https://github.com/example/client/releases/download/v1.0.0/client-windows-x64.zip".into(),
                digest: Some(format!("sha256:{digest}")),
                state: "uploaded".into(),
            }],
        };
        (recipe, release)
    }
    #[test]
    fn cached_inspection_repairs_a_wrong_or_empty_entrypoint_without_writing_a_subscription() {
        let root = tempfile::tempdir().unwrap();
        let (mut recipe, release) = fixture(root.path());
        let preview = inspect_cached_github_zip(root.path(), &recipe, &release).unwrap();
        assert_eq!(preview.layout.launch_paths(0), ["release/ActualClient.exe"]);
        recipe.entrypoint.clear();
        assert!(inspect_cached_github_zip(root.path(), &recipe, &release).is_ok());
        assert!(recipe.entrypoint.is_empty());
        assert!(!root.path().join("github-subscriptions.json").exists());
        assert!(!root.path().join("release").exists());
    }
    #[test]
    fn cache_digest_and_release_identity_cannot_be_bypassed() {
        let root = tempfile::tempdir().unwrap();
        let (recipe, mut release) = fixture(root.path());
        let preview = inspect_cached_github_zip(root.path(), &recipe, &release).unwrap();
        assert!(preview.matches(&recipe, &release));
        release.id += 1;
        assert!(!preview.matches(&recipe, &release));
        let path = root.path().join(format!("{}.zip", preview.sha256));
        let mut bytes = fs::read(&path).unwrap();
        bytes[0] ^= 1;
        fs::write(path, bytes).unwrap();
        assert!(inspect_cached_github_zip(root.path(), &recipe, &release).is_err());
    }
    #[test]
    fn missing_cache_is_an_error_not_a_silent_download() {
        let root = tempfile::tempdir().unwrap();
        let (recipe, release) = fixture(root.path());
        let empty = root.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(
            inspect_cached_github_zip(&empty, &recipe, &release)
                .unwrap_err()
                .to_string()
                .contains("没有找到")
        );
        assert_eq!(fs::read_dir(empty).unwrap().count(), 0);
    }
}
