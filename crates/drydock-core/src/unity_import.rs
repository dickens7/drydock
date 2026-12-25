//! Import a structured offline Unity bundle into a repository without modifying the source.
use super::{
    CoreError, PackageWriteGuard, UnityPackageScan, compute_file_sha256, lock_package_writes,
    scan_unity_package, write_atomic,
};
use chrono::Utc;
use drydock_manifest::{
    AppManifest, Artifact, ArtifactFormat, CURRENT_SCHEMA_VERSION, UnityBasePackage, UnityEditorManifest,
    UnityInstallSpec, UnityModule,
};
use std::fs;
use std::path::{Path, PathBuf};

fn safe_relative(path: &Path) -> Result<String, CoreError> {
    let text = path
        .to_str()
        .ok_or_else(|| CoreError::Archive("Unity 包含非 Unicode 文件名，无法生成跨平台清单".into()))?;
    let text = text.replace('\\', "/");
    let normalized = drydock_manifest::validate_rel_path(&text)
        .map_err(|error| CoreError::Archive(format!("Unity 包内路径无效 {text}：{error}")))?;
    if normalized == "." || normalized.starts_with("../") {
        return Err(CoreError::Archive(format!("Unity 包内路径越界：{text}")));
    }
    Ok(normalized)
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    root: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), CoreError> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| CoreError::io_path("读取 Unity 原始包目录", source, error))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| CoreError::io_path("遍历 Unity 原始包目录", source, error))?;
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| CoreError::io_path("读取 Unity 包文件信息", &path, error))?;
        super::reject_link(&path, &metadata)?;
        let relative = path
            .strip_prefix(root)
            .map_err(|error| CoreError::Archive(format!("Unity 相对路径无效：{error}")))?;
        let relative_text = safe_relative(relative)?;
        let target = destination.join(relative);
        if metadata.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|error| CoreError::io_path("创建 Unity 仓库目录", &target, error))?;
            copy_tree(&path, destination, root, files)?;
        } else if metadata.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| CoreError::io_path("创建 Unity 组件目录", parent, error))?;
            }
            if target.exists() {
                if compute_file_sha256(&path)? != compute_file_sha256(&target)? {
                    return Err(CoreError::InstallFailed(format!(
                        "仓库中已存在不同内容的文件，拒绝覆盖：{}",
                        target.display()
                    )));
                }
            } else {
                fs::copy(&path, &target)
                    .map_err(|error| CoreError::io_path("复制 Unity 离线文件", &target, error))?;
            }
            files.push((relative_text, target));
        } else {
            return Err(CoreError::Archive(format!(
                "不支持的 Unity 包文件类型：{}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn artifact(path: &str, file: &Path, format: ArtifactFormat) -> Result<Artifact, CoreError> {
    let metadata =
        fs::metadata(file).map_err(|error| CoreError::io_path("读取 Unity 发布文件", file, error))?;
    Ok(Artifact {
        url: path.into(),
        format,
        size: metadata.len(),
        uncompressed_size: None,
        sha256: compute_file_sha256(file)?,
    })
}

/// Materialize only recognized components. Discovery itself never reads payloads;
/// hashes are computed here, during explicit publication/metadata repair.
pub(super) fn manifest_from_scan(
    scan: &UnityPackageScan,
    root: &Path,
    changeset: Option<String>,
) -> Result<UnityEditorManifest, CoreError> {
    scan.ensure_publishable()?;
    let mut modules = Vec::with_capacity(scan.modules.len());
    for candidate in &scan.modules {
        let payload = artifact(
            &candidate.relative_path,
            &root.join(&candidate.relative_path),
            candidate.format,
        )?;
        if payload.size != candidate.size {
            return Err(CoreError::InstallFailed(format!(
                "Component changed during publication: {}",
                candidate.relative_path
            )));
        }
        modules.push(UnityModule {
            id: candidate.id.clone(),
            name: candidate.name.clone(),
            description: format!("Source: {}", candidate.relative_path),
            parent: candidate.depends_on.first().cloned(),
            default_selected: false,
            depends_on: candidate.depends_on.clone(),
            prerequisites: Vec::new(),
            unity_hub_id: Some(candidate.id.clone()),
            artifact: payload,
            install: candidate.install.clone(),
        });
    }
    let version = &scan.version;
    let display_version = version
        .strip_prefix("6000.")
        .map(|rest| format!("6.{rest}"))
        .unwrap_or_else(|| version.clone());
    let base = artifact(
        &scan.editor_relative_path,
        &root.join(&scan.editor_relative_path),
        ArtifactFormat::Exe,
    )?;
    if base.size != scan.editor_size {
        return Err(CoreError::InstallFailed(
            "Editor package changed during publication".into(),
        ));
    }
    let manifest = UnityEditorManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        id: format!("unity-{version}"),
        name: format!("Unity {display_version}"),
        version: version.clone(),
        changeset: changeset.filter(|text| !text.trim().is_empty()),
        default_subdir: format!("Unity/{display_version}"),
        allow_custom_dir: true,
        entrypoint: "Editor/Unity.exe".into(),
        base: UnityBasePackage {
            artifact: base,
            install: UnityInstallSpec::NsisInstaller {
                requires_elevation: true,
                silent_args: vec!["/S".into()],
                dir_flag_prefix: "/D=".into(),
                success_exit_codes: vec![0],
            },
        },
        modules,
    };
    manifest.validate()?;
    let all_ids = manifest.modules.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    manifest.resolve_module_order(&all_ids)?;
    Ok(manifest)
}

/// Copies the complete original bundle to apps/<id>, creates an installable manifest,
/// and returns its path. The source is read-only; no bundled scripts are executed.
pub fn publish_unity_package(
    version: &str,
    changeset: Option<String>,
    source_dir: &Path,
    app_dir: &Path,
) -> Result<PathBuf, CoreError> {
    let version = version.trim();
    super::validate_package_version(version)?;
    let scan = scan_unity_package(source_dir)?;
    scan.ensure_publishable()?;
    if scan.version != version.to_ascii_lowercase() {
        return Err(CoreError::InstallFailed(format!(
            "Unity version mismatch: requested {version}, detected {}",
            scan.version
        )));
    }
    let metadata = fs::symlink_metadata(source_dir)
        .map_err(|error| CoreError::io_path("读取 Unity 原始包目录", source_dir, error))?;
    super::reject_link(source_dir, &metadata)?;
    if !metadata.is_dir() {
        return Err(CoreError::InstallFailed("Unity 原始包必须是目录".into()));
    }
    let source = source_dir
        .canonicalize()
        .map_err(|error| CoreError::io_path("解析 Unity 原始包目录", source_dir, error))?;
    let root_parent = app_dir
        .parent()
        .ok_or_else(|| CoreError::InstallFailed("Unity 发布目录缺少父目录".into()))?;
    fs::create_dir_all(root_parent)
        .map_err(|error| CoreError::io_path("创建 Unity 应用仓库目录", root_parent, error))?;
    let destination_parent = root_parent
        .canonicalize()
        .map_err(|error| CoreError::io_path("解析 Unity 应用仓库目录", root_parent, error))?;
    if destination_parent.starts_with(&source) || source.starts_with(&destination_parent) {
        return Err(CoreError::InstallFailed(
            "Unity 原始包目录与发布仓库不能互相包含".into(),
        ));
    }
    let _guard: PackageWriteGuard = lock_package_writes(app_dir)?;
    if app_dir.exists() {
        return Err(CoreError::InstallFailed(format!(
            "目标 Unity 版本目录已存在，为避免覆盖现有发布内容，已停止导入：{}",
            app_dir.display()
        )));
    }
    let staging = tempfile::Builder::new()
        .prefix(".unity-import-")
        .tempdir_in(root_parent)
        .map_err(|error| CoreError::io_path("创建 Unity 发布暂存目录", root_parent, error))?;
    let staging_dir = staging.path().to_path_buf();

    let mut files = Vec::new();
    copy_tree(&source, &staging_dir, &source, &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let staged_scan = scan_unity_package(&staging_dir)?;
    if staged_scan != scan {
        return Err(CoreError::InstallFailed(
            "Unity source layout or file sizes changed while copying; please scan again.".into(),
        ));
    }
    let manifest = AppManifest::UnityEditor(manifest_from_scan(&staged_scan, &staging_dir, changeset)?);
    let manifest_path = staging_dir.join("manifest.json");
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    AppManifest::from_json_bytes(&bytes)?;
    write_atomic(&manifest_path, &bytes)?;

    let report = staging_dir.join("IMPORT-REPORT.txt");
    let mut text = format!(
        "Unity {version} offline package import\nSource: {}\n\n",
        source.display()
    );
    text.push_str("Original directory layout preserved. Bundled scripts and activation archives were copied as inert resources and were not executed.\n\n");
    text.push_str(&format!(
        "Base editor: {}\nRecognized optional modules: {}\n",
        scan.editor_relative_path,
        scan.modules.len()
    ));
    for module in &scan.modules {
        text.push_str(&format!(
            "{} | {} | {} bytes | {}\n",
            module.id, module.name, module.size, module.relative_path
        ));
    }
    for warning in &scan.warnings {
        text.push_str(&format!("WARNING: {warning}\n"));
    }
    for path in &scan.auxiliary_files {
        text.push_str(&format!("Not an installation module: {path}\n"));
    }
    text.push_str(&format!(
        "\nPreserved files: {}\nImported at: {}\n",
        files.len(),
        Utc::now()
    ));
    write_atomic(&report, text.as_bytes())?;
    fs::rename(&staging_dir, app_dir)
        .map_err(|error| CoreError::io_path("提交 Unity 仓库导入目录", app_dir, error))?;
    Ok(app_dir.join("manifest.json"))
}
