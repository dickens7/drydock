use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::Utc;
use drydock_manifest::{
    AppKind, AppManifest, Artifact, ArtifactFormat, CURRENT_SCHEMA_VERSION, Catalog, CatalogAppSummary,
    ChannelRelease, LauncherManifest, LauncherPointer, PlatformBundle, PortableManifest, PortableRelease,
    SignedArtifact, SignedKeypair, UnityBasePackage, UnityEditorManifest, UnityInstallSpec, UnityModule,
    sha256_hex, sign_bytes_base64, sign_sha256_hex_base64, validate_app_id, validate_rel_path,
};
use semver::Version;
use tempfile::NamedTempFile;

use crate::archive::compute_file_sha256;
use crate::error::CoreError;
use crate::state_store::write_atomic;

static PACKAGE_WRITES: Mutex<()> = Mutex::new(());

struct PackageWriteGuard {
    _process_guard: MutexGuard<'static, ()>,
    _file: File,
}

fn lock_package_writes(output: &Path) -> Result<PackageWriteGuard, CoreError> {
    let process_guard = PACKAGE_WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let lock_dir = match output.parent() {
        Some(parent) if parent.file_name().is_some_and(|name| name == "apps") => {
            parent.parent().unwrap_or(output)
        }
        _ => output,
    };
    fs::create_dir_all(lock_dir).map_err(|e| CoreError::io_path("创建仓库目录", lock_dir, e))?;
    let lock_path = lock_dir.join(".drydock-package.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| CoreError::io_path("打开仓库写入锁", &lock_path, e))?;
    file.lock()
        .map_err(|e| CoreError::io_path("等待仓库写入锁", &lock_path, e))?;
    Ok(PackageWriteGuard {
        _process_guard: process_guard,
        _file: file,
    })
}

#[derive(Debug, Clone)]
pub struct KeygenResult {
    pub private_key_path: PathBuf,
    pub public_key_path: PathBuf,
    pub public_key_bytes: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct PortablePackOptions {
    pub id: String,
    pub name: String,
    pub version: String,
    pub input: PathBuf,
    pub entrypoint: Option<String>,
    pub subdir: Option<String>,
    pub category: Option<String>,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub out_dir: PathBuf,
    pub notes: String,
}

#[derive(Debug, Clone)]
pub struct LauncherPackOptions {
    pub version: String,
    pub channel: String,
    pub platform: String,
    pub launcher_exe: PathBuf,
    pub helper_exe: Option<PathBuf>,
    pub key_path: PathBuf,
    pub mandatory: bool,
    pub notes: String,
    pub out_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct InstalledAppPackOptions {
    pub manifest: PortableManifest,
    pub version: String,
    pub input_dir: PathBuf,
    pub out_dir: PathBuf,
}

/// Archives an existing app installation and writes a Portable manifest into a repository.
/// The source installation is read-only and remains in place.
pub fn pack_installed_app(opts: &InstalledAppPackOptions) -> Result<PathBuf, CoreError> {
    let input_dir = validate_directory_input(&opts.input_dir, &opts.out_dir, &opts.manifest.entrypoint)?;
    validate_package_version(&opts.version)?;
    opts.manifest.validate()?;
    validate_package_rel_path(&opts.manifest.default_subdir)?;
    let _guard = lock_package_writes(&opts.out_dir)?;
    let mut manifest = opts.manifest.clone();
    manifest.schema_version = CURRENT_SCHEMA_VERSION;
    manifest.entrypoint = validate_package_rel_path(&manifest.entrypoint)?;
    manifest.default_subdir = validate_package_rel_path(&manifest.default_subdir)?;
    let previous = read_manifest_destination(&manifest.id, &opts.out_dir)?;
    let staged = archive_directory(&input_dir, &opts.out_dir)?;
    let artifact = publish_artifact(staged, &manifest.id, ArtifactFormat::Zip, &opts.out_dir)?;
    let release = PortableRelease {
        version: opts.version.clone(),
        published_at: Utc::now(),
        release_notes: "从已有安装目录迁移并打包".to_owned(),
        artifact,
        strip_components: 0,
    };
    write_portable_manifest(&mut manifest, release, previous, &opts.out_dir)
}

fn validate_package_version(version: &str) -> Result<(), CoreError> {
    if version.is_empty()
        || version.len() > 128
        || version.trim() != version
        || version.ends_with('.')
        || version
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || matches!(version, "." | "..")
    {
        return Err(CoreError::InstallFailed(
            "版本号不能为空或包含文件路径字符".into(),
        ));
    }
    Ok(())
}

fn validate_package_rel_path(path: &str) -> Result<String, CoreError> {
    let normalized = validate_rel_path(path)?;
    if normalized == "."
        || normalized
            .chars()
            .any(|c| c.is_control() || "<>:\"|?*".contains(c))
    {
        return Err(CoreError::InstallFailed(format!("应用相对路径无效：{path}")));
    }
    Ok(normalized)
}

fn normalized_absolute(path: &Path) -> Result<PathBuf, CoreError> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::InstallFailed("输出目录不能为空".into()));
    }
    let absolute = std::path::absolute(path).map_err(|e| CoreError::io_path("解析输出目录", path, e))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            value => normalized.push(value.as_os_str()),
        }
    }
    let ancestor = normalized
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| CoreError::InstallFailed("无法解析输出目录的上级目录".into()))?;
    let resolved = ancestor
        .canonicalize()
        .map_err(|e| CoreError::io_path("解析输出目录", ancestor, e))?;
    let suffix = normalized
        .strip_prefix(ancestor)
        .map_err(|e| CoreError::InstallFailed(format!("输出目录无效：{e}")))?;
    Ok(resolved.join(suffix))
}

fn comparison_path(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_owned()
    }
}

fn reject_link(path: &Path, metadata: &Metadata) -> Result<(), CoreError> {
    #[cfg(windows)]
    let is_link = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let is_link = metadata.file_type().is_symlink();
    if is_link {
        return Err(CoreError::Archive(format!(
            "目录包含符号链接或重解析点，无法打包：{}",
            path.display()
        )));
    }
    Ok(())
}

fn validate_directory_input(input: &Path, output: &Path, entrypoint: &str) -> Result<PathBuf, CoreError> {
    let metadata = fs::symlink_metadata(input).map_err(|e| CoreError::io_path("读取应用目录", input, e))?;
    reject_link(input, &metadata)?;
    if !metadata.is_dir() {
        return Err(CoreError::InstallFailed(format!(
            "应用目录不存在：{}",
            input.display()
        )));
    }
    let root = input
        .canonicalize()
        .map_err(|e| CoreError::io_path("解析应用目录", input, e))?;
    let out_dir = normalized_absolute(output)?;
    if comparison_path(&out_dir).starts_with(comparison_path(&root)) {
        return Err(CoreError::InstallFailed(
            "输出目录不能位于待打包的应用目录内".into(),
        ));
    }
    let entrypoint = validate_package_rel_path(entrypoint)?;
    let mut entry = root.clone();
    for segment in entrypoint.split('/') {
        entry.push(segment);
        let metadata =
            fs::symlink_metadata(&entry).map_err(|e| CoreError::io_path("读取应用入口", &entry, e))?;
        reject_link(&entry, &metadata)?;
    }
    if !entry.is_file() {
        return Err(CoreError::InstallFailed(format!(
            "应用目录中找不到入口文件：{entrypoint}"
        )));
    }
    Ok(root)
}

fn archive_directory(input: &Path, output: &Path) -> Result<NamedTempFile, CoreError> {
    fs::create_dir_all(output).map_err(|e| CoreError::io_path("创建应用输出目录", output, e))?;
    let mut staged =
        NamedTempFile::new_in(output).map_err(|e| CoreError::io_path("创建应用临时压缩包", output, e))?;
    let mut archive = zip::ZipWriter::new(staged.as_file_mut());
    append_installation_to_zip(&mut archive, input, input)?;
    archive
        .finish()
        .map_err(|e| CoreError::Archive(format!("完成应用压缩包失败：{e}")))?;
    staged
        .as_file()
        .sync_all()
        .map_err(|e| CoreError::io_path("刷新应用压缩包", staged.path(), e))?;
    Ok(staged)
}

fn append_installation_to_zip<W: Write + io::Seek>(
    archive: &mut zip::ZipWriter<W>,
    root: &Path,
    dir: &Path,
) -> Result<(), CoreError> {
    let mut entries = fs::read_dir(dir)
        .map_err(|e| CoreError::io_path("读取安装目录", dir, e))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| CoreError::io_path("读取安装目录项", dir, e))?;
    entries.sort();
    for path in entries {
        let metadata =
            fs::symlink_metadata(&path).map_err(|e| CoreError::io_path("读取安装文件信息", &path, e))?;
        reject_link(&path, &metadata)?;
        let rel = path
            .strip_prefix(root)
            .map_err(|e| CoreError::Archive(format!("安装文件路径无效：{e}")))?;
        let rel_name = rel
            .to_str()
            .ok_or_else(|| CoreError::Archive("应用文件名不是有效的 Unicode".into()))?
            .replace('\\', "/");
        validate_package_rel_path(&rel_name)?;
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(metadata.len() >= u64::from(u32::MAX));
        if metadata.is_dir() {
            archive
                .add_directory(format!("{rel_name}/"), options)
                .map_err(|e| CoreError::Archive(format!("写入目录到压缩包失败：{e}")))?;
            append_installation_to_zip(archive, root, &path)?;
        } else if metadata.is_file() {
            archive
                .start_file(rel_name, options)
                .map_err(|e| CoreError::Archive(format!("写入文件到压缩包失败：{e}")))?;
            let mut file = fs::File::open(&path).map_err(|e| CoreError::io_path("打开安装文件", &path, e))?;
            let copied =
                io::copy(&mut file, archive).map_err(|e| CoreError::io_path("压缩安装文件", &path, e))?;
            let after = file
                .metadata()
                .map_err(|e| CoreError::io_path("检查安装文件", &path, e))?;
            if copied != metadata.len() || after.modified().ok() != metadata.modified().ok() {
                return Err(CoreError::Archive(format!(
                    "打包时文件发生变化，请关闭应用后重试：{}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

fn publish_artifact(
    staged: NamedTempFile,
    id: &str,
    format: ArtifactFormat,
    output: &Path,
) -> Result<Artifact, CoreError> {
    let sha256 = compute_file_sha256(staged.path())?;
    let size = staged
        .as_file()
        .metadata()
        .map_err(|e| CoreError::io_path("读取应用包信息", staged.path(), e))?
        .len();
    let extension = match format {
        ArtifactFormat::RawExe => "exe",
        ArtifactFormat::Zip => "zip",
        ArtifactFormat::TarZst => "tar.zst",
        _ => return Err(CoreError::InstallFailed("不支持的绿色应用包格式".into())),
    };
    let filename = format!("{id}-{sha256}.{extension}");
    let target = output.join(&filename);
    if target.exists() {
        if compute_file_sha256(&target)? != sha256 {
            return Err(CoreError::InstallFailed(format!(
                "仓库中已有内容不匹配的应用包：{}",
                target.display()
            )));
        }
    } else {
        staged
            .persist_noclobber(&target)
            .map_err(|e| CoreError::io_path("发布应用包", &target, e.error))?;
    }
    Ok(Artifact {
        url: filename,
        format,
        size,
        uncompressed_size: None,
        sha256,
    })
}

fn version_order(left: &str, right: &str) -> Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        _ => left.cmp(right),
    }
}

fn write_portable_manifest(
    manifest: &mut PortableManifest,
    release: PortableRelease,
    previous: Option<PortableManifest>,
    output: &Path,
) -> Result<PathBuf, CoreError> {
    let path = output.join("manifest.json");
    let mut releases = match previous {
        Some(previous) => {
            let keep_previous_metadata = previous
                .releases
                .iter()
                .any(|existing| version_order(&release.version, &existing.version) == Ordering::Less);
            let releases = previous.releases.clone();
            if keep_previous_metadata {
                *manifest = previous;
            }
            releases
        }
        None => Vec::new(),
    };
    releases.retain(|old| old.version != release.version);
    releases.push(release);
    releases.sort_by(|left, right| version_order(&right.version, &left.version));
    manifest.releases = releases;
    manifest.validate()?;
    let bytes = serde_json::to_vec_pretty(&AppManifest::Portable(manifest.clone()))?;
    AppManifest::from_json_bytes(&bytes)?;
    write_atomic(&path, &bytes)?;
    Ok(path)
}

fn read_manifest_destination(id: &str, output: &Path) -> Result<Option<PortableManifest>, CoreError> {
    let path = output.join("manifest.json");
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path).map_err(|e| CoreError::io_path("读取已有应用清单", &path, e))?;
    match AppManifest::from_json_bytes(&bytes)? {
        AppManifest::Portable(previous) if previous.id == id => Ok(Some(previous)),
        _ => Err(CoreError::InstallFailed("输出目录已有其他应用的清单".into())),
    }
}

/// Generates a new Ed25519 release signing keypair inside `out_dir`.
pub fn generate_keypair(out_dir: &Path) -> Result<KeygenResult, CoreError> {
    fs::create_dir_all(out_dir).map_err(|e| CoreError::io_path("创建密钥目录", out_dir, e))?;
    let kp = SignedKeypair::generate();
    let priv_path = out_dir.join("drydock-release.key");
    let pub_path = out_dir.join("drydock-release.pub");
    fs::write(&priv_path, format!("{}\n", kp.secret_key_base64))
        .map_err(|e| CoreError::io_path("写入私钥", &priv_path, e))?;
    fs::write(&pub_path, format!("{}\n", kp.public_key_base64))
        .map_err(|e| CoreError::io_path("写入公钥", &pub_path, e))?;
    Ok(KeygenResult {
        private_key_path: priv_path,
        public_key_path: pub_path,
        public_key_bytes: kp.public_key_bytes,
    })
}

/// Signs any file with an Ed25519 private key and writes `<file>.sig`.
pub fn sign_file(key_path: &Path, file: &Path) -> Result<PathBuf, CoreError> {
    let secret = fs::read_to_string(key_path).map_err(|e| CoreError::io_path("读取私钥", key_path, e))?;
    let payload = fs::read(file).map_err(|e| CoreError::io_path("读取待签名文件", file, e))?;
    let sig = sign_bytes_base64(&secret, &payload)?;
    let sig_path = PathBuf::from(format!("{}.sig", file.display()));
    write_atomic(&sig_path, format!("{sig}\n").as_bytes())?;
    Ok(sig_path)
}

fn detect_portable_format(path: &Path) -> Result<ArtifactFormat, CoreError> {
    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower.ends_with(".tar.zst") {
        Ok(ArtifactFormat::TarZst)
    } else if lower.ends_with(".zip") {
        Ok(ArtifactFormat::Zip)
    } else if lower.ends_with(".exe") {
        Ok(ArtifactFormat::RawExe)
    } else {
        Err(CoreError::InstallFailed(format!(
            "不支持的便携应用文件格式 `{lower}`，需要 .exe、.zip 或 .tar.zst"
        )))
    }
}

/// Publishes an executable, archive, or application directory and generates `manifest.json`.
pub fn pack_portable(opts: &PortablePackOptions) -> Result<PathBuf, CoreError> {
    validate_app_id(&opts.id)?;
    validate_package_version(&opts.version)?;
    let input_metadata = fs::symlink_metadata(&opts.input)
        .map_err(|e| CoreError::io_path("读取应用源文件", &opts.input, e))?;
    reject_link(&opts.input, &input_metadata)?;
    let is_directory = input_metadata.is_dir();
    let format = if is_directory {
        ArtifactFormat::Zip
    } else {
        detect_portable_format(&opts.input)?
    };
    let filename = opts
        .input
        .file_name()
        .ok_or_else(|| CoreError::InstallFailed("输入文件缺少文件名".into()))?
        .to_string_lossy()
        .into_owned();
    let entrypoint = opts
        .entrypoint
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if is_directory {
                return None;
            }
            if format == ArtifactFormat::RawExe {
                Some(filename.clone())
            } else {
                Some(format!("{}.exe", opts.id))
            }
        })
        .ok_or_else(|| CoreError::InstallFailed("打包应用目录时，需要填写目录内的启动文件相对路径".into()))?;
    let entrypoint = validate_package_rel_path(&entrypoint)?;
    let input = if is_directory {
        validate_directory_input(&opts.input, &opts.out_dir, &entrypoint)?
    } else {
        if !input_metadata.is_file() {
            return Err(CoreError::InstallFailed("请选择普通文件或应用目录".into()));
        }
        opts.input.clone()
    };

    let mut manifest = PortableManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        id: opts.id.clone(),
        name: opts.name.clone(),
        default_subdir: opts
            .subdir
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Tools/{}", opts.id)),
        allow_custom_dir: true,
        entrypoint,
        default_args: Vec::new(),
        env: BTreeMap::new(),
        keep_paths: Vec::new(),
        category: opts.category.clone().filter(|s| !s.trim().is_empty()),
        summary: opts.summary.clone().filter(|s| !s.trim().is_empty()),
        tags: opts.tags.clone(),
        create_desktop_shortcut: false,
        create_start_menu_shortcut: true,
        releases: Vec::new(),
    };
    validate_package_rel_path(&manifest.default_subdir)?;
    let _guard = lock_package_writes(&opts.out_dir)?;
    let previous = read_manifest_destination(&manifest.id, &opts.out_dir)?;
    if let Some(previous) = &previous {
        manifest.allow_custom_dir = previous.allow_custom_dir;
        manifest.default_args = previous.default_args.clone();
        manifest.env = previous.env.clone();
        manifest.keep_paths = previous.keep_paths.clone();
        manifest.create_desktop_shortcut = previous.create_desktop_shortcut;
        manifest.create_start_menu_shortcut = previous.create_start_menu_shortcut;
    }
    fs::create_dir_all(&opts.out_dir).map_err(|e| CoreError::io_path("创建输出目录", &opts.out_dir, e))?;
    let staged = if is_directory {
        archive_directory(&input, &opts.out_dir)?
    } else {
        let mut staged = NamedTempFile::new_in(&opts.out_dir)
            .map_err(|e| CoreError::io_path("创建应用包临时文件", &opts.out_dir, e))?;
        let mut source = File::open(&input).map_err(|e| CoreError::io_path("打开应用包", &input, e))?;
        io::copy(&mut source, staged.as_file_mut())
            .map_err(|e| CoreError::io_path("复制应用包", &input, e))?;
        staged
            .as_file()
            .sync_all()
            .map_err(|e| CoreError::io_path("刷新应用包", staged.path(), e))?;
        staged
    };
    let artifact = publish_artifact(staged, &opts.id, format, &opts.out_dir)?;
    let icon_out = opts.out_dir.join("icon.png");
    if format == ArtifactFormat::RawExe
        && !icon_out.is_file()
        && let Some(png_bytes) = drydock_win::extract_file_icon_png(&opts.out_dir.join(&artifact.url))
    {
        let _ = write_atomic(&icon_out, &png_bytes);
    }
    let release = PortableRelease {
        version: opts.version.clone(),
        published_at: Utc::now(),
        release_notes: opts.notes.clone(),
        artifact,
        strip_components: 0,
    };
    write_portable_manifest(&mut manifest, release, previous, &opts.out_dir)
}

/// Scans a directory containing official Unity NSIS `.exe` installers & Android SDK/NDK/JDK
/// archives and writes `manifest.json`.
pub fn pack_unity(version: &str, changeset: Option<String>, dir: &Path) -> Result<PathBuf, CoreError> {
    validate_package_version(version)?;
    let _guard = lock_package_writes(dir)?;
    let mut base_file: Option<(String, PathBuf)> = None;
    let mut modules = Vec::new();

    for entry in fs::read_dir(dir).map_err(|e| CoreError::io_path("读取 Unity 目录", dir, e))? {
        let entry = entry.map_err(|e| CoreError::io_path("遍历 Unity 目录", dir, e))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().into_owned();
        let lower = fname.to_ascii_lowercase();

        if lower.starts_with("unitysetup64") && lower.ends_with(".exe") {
            base_file = Some((fname, path));
            continue;
        }

        if let Some(module) = classify_unity_module(&fname, &path)? {
            modules.push(module);
        }
    }

    let (base_name, base_path) = base_file
        .ok_or_else(|| CoreError::InstallFailed("目录中未找到 `UnitySetup64*.exe` 主安装包".into()))?;

    let base_size = fs::metadata(&base_path)
        .map_err(|e| CoreError::io_path("读取主安装包信息", &base_path, e))?
        .len();
    let base_sha = compute_file_sha256(&base_path)?;

    let app_id = format!("unity-{}", version.to_ascii_lowercase());
    validate_app_id(&app_id)?;

    let manifest = AppManifest::UnityEditor(UnityEditorManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        id: app_id,
        name: format!("Unity {version}"),
        version: version.to_owned(),
        changeset: changeset.filter(|s| !s.trim().is_empty()),
        default_subdir: format!("Unity/{version}"),
        allow_custom_dir: true,
        entrypoint: "Editor/Unity.exe".to_owned(),
        base: UnityBasePackage {
            artifact: Artifact {
                url: base_name,
                format: ArtifactFormat::Exe,
                size: base_size,
                uncompressed_size: None,
                sha256: base_sha,
            },
            install: UnityInstallSpec::NsisInstaller {
                requires_elevation: true,
                silent_args: vec!["/S".to_owned()],
                dir_flag_prefix: "/D=".to_owned(),
                success_exit_codes: vec![0],
            },
        },
        modules,
    });

    let out_manifest = dir.join("manifest.json");
    manifest.validate()?;
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    write_atomic(&out_manifest, &bytes)?;
    Ok(out_manifest)
}

fn classify_unity_module(fname: &str, path: &Path) -> Result<Option<UnityModule>, CoreError> {
    let lower = fname.to_ascii_lowercase();
    let size = fs::metadata(path)
        .map_err(|e| CoreError::io_path("读取模块文件信息", path, e))?
        .len();

    if lower.ends_with(".exe") && lower.contains("android") {
        return Ok(Some(nsis_module(
            "android",
            "Android Build Support",
            "Unity 官方 Android 构建支持安装包",
            true,
            vec![],
            fname,
            size,
            compute_file_sha256(path)?,
        )));
    }
    if lower.ends_with(".exe") && lower.contains("windows") && lower.contains("il2cpp") {
        return Ok(Some(nsis_module(
            "windows-il2cpp",
            "Windows Build Support (IL2CPP)",
            "Unity 官方 Windows IL2CPP 构建支持安装包",
            true,
            vec!["vs-build-tools-2022".to_owned()],
            fname,
            size,
            compute_file_sha256(path)?,
        )));
    }
    if lower.ends_with(".exe") && lower.contains("webgl") {
        return Ok(Some(nsis_module(
            "webgl",
            "WebGL Build Support",
            "Unity 官方 WebGL 构建支持安装包",
            false,
            vec![],
            fname,
            size,
            compute_file_sha256(path)?,
        )));
    }

    let archive_fmt = if lower.ends_with(".tar.zst") {
        Some(ArtifactFormat::TarZst)
    } else if lower.ends_with(".zip") {
        Some(ArtifactFormat::Zip)
    } else {
        None
    };

    if let Some(format) = archive_fmt {
        if lower.contains("ndk") {
            return Ok(Some(android_archive_module(
                "android-ndk",
                "Android NDK",
                "Android NDK 离线工具包",
                "android-ndk",
                "Editor/Data/PlaybackEngines/AndroidPlayer/NDK",
                1,
                fname,
                format,
                size,
                compute_file_sha256(path)?,
            )));
        }
        if lower.contains("jdk") || lower.contains("openjdk") {
            return Ok(Some(android_archive_module(
                "android-open-jdk",
                "OpenJDK",
                "Android 构建所需 OpenJDK 工具包",
                "android-open-jdk",
                "Editor/Data/PlaybackEngines/AndroidPlayer/OpenJDK",
                1,
                fname,
                format,
                size,
                compute_file_sha256(path)?,
            )));
        }
        if lower.contains("sdk") {
            return Ok(Some(android_archive_module(
                "android-sdk",
                "Android SDK",
                "Android SDK 离线工具包",
                "android-sdk-platform-tools",
                "Editor/Data/PlaybackEngines/AndroidPlayer/SDK",
                0,
                fname,
                format,
                size,
                compute_file_sha256(path)?,
            )));
        }
    }

    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn nsis_module(
    id: &str,
    name: &str,
    description: &str,
    default_selected: bool,
    prerequisites: Vec<String>,
    fname: &str,
    size: u64,
    sha256: String,
) -> UnityModule {
    UnityModule {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.to_owned(),
        parent: None,
        default_selected,
        depends_on: vec![],
        prerequisites,
        unity_hub_id: Some(id.to_owned()),
        artifact: Artifact {
            url: fname.to_owned(),
            format: ArtifactFormat::Exe,
            size,
            uncompressed_size: None,
            sha256,
        },
        install: UnityInstallSpec::NsisInstaller {
            requires_elevation: true,
            silent_args: vec!["/S".to_owned()],
            dir_flag_prefix: "/D=".to_owned(),
            success_exit_codes: vec![0],
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn android_archive_module(
    id: &str,
    name: &str,
    description: &str,
    hub_id: &str,
    extract_to: &str,
    strip_components: usize,
    fname: &str,
    format: ArtifactFormat,
    size: u64,
    sha256: String,
) -> UnityModule {
    UnityModule {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.to_owned(),
        parent: Some("android".to_owned()),
        default_selected: true,
        depends_on: vec!["android".to_owned()],
        prerequisites: vec![],
        unity_hub_id: Some(hub_id.to_owned()),
        artifact: Artifact {
            url: fname.to_owned(),
            format,
            size,
            uncompressed_size: None,
            sha256,
        },
        install: UnityInstallSpec::Archive {
            extract_to: extract_to.to_owned(),
            strip_components,
        },
    }
}

/// Generates signed `launcher.json` + `launcher.json.sig` for Drydock self-updates.
pub fn pack_launcher(opts: &LauncherPackOptions) -> Result<(PathBuf, PathBuf), CoreError> {
    let version = Version::parse(opts.version.trim())
        .map_err(|e| CoreError::InstallFailed(format!("无效的版本号 `{}`: {e}", opts.version)))?;
    let secret =
        fs::read_to_string(&opts.key_path).map_err(|e| CoreError::io_path("读取私钥", &opts.key_path, e))?;
    fs::create_dir_all(&opts.out_dir).map_err(|e| CoreError::io_path("创建输出目录", &opts.out_dir, e))?;

    let sign_bin = |src: &Path| -> Result<SignedArtifact, CoreError> {
        let fname = src
            .file_name()
            .ok_or_else(|| CoreError::InstallFailed("可执行文件缺少文件名".into()))?
            .to_string_lossy()
            .into_owned();
        let dest = opts.out_dir.join(&fname);
        if src.canonicalize().ok() != dest.canonicalize().ok() {
            fs::copy(src, &dest).map_err(|e| CoreError::io_path("复制二进制文件", &dest, e))?;
        }
        let size = fs::metadata(&dest)
            .map_err(|e| CoreError::io_path("读取二进制信息", &dest, e))?
            .len();
        let sha256 = compute_file_sha256(&dest)?;
        let signature = sign_sha256_hex_base64(&secret, &sha256)?;
        Ok(SignedArtifact {
            url: fname,
            format: ArtifactFormat::RawExe,
            size,
            sha256,
            signature,
        })
    };

    let launcher_art = sign_bin(&opts.launcher_exe)?;
    let helper_art = match &opts.helper_exe {
        Some(p) => Some(sign_bin(p)?),
        None => None,
    };

    let mut platforms = BTreeMap::new();
    platforms.insert(
        opts.platform.clone(),
        PlatformBundle {
            launcher: launcher_art,
            helper: helper_art,
        },
    );

    let mut channels = BTreeMap::new();
    channels.insert(
        opts.channel.clone(),
        ChannelRelease {
            version,
            published_at: Utc::now(),
            mandatory: opts.mandatory,
            min_supported_version: None,
            release_notes: opts.notes.clone(),
            platforms,
        },
    );

    let manifest = LauncherManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        channels,
    };
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    let sig = sign_bytes_base64(&secret, &bytes)?;

    let json_path = opts.out_dir.join("launcher.json");
    let sig_path = opts.out_dir.join("launcher.json.sig");
    fs::write(&json_path, &bytes).map_err(|e| CoreError::io_path("写入 launcher.json", &json_path, e))?;
    fs::write(&sig_path, format!("{sig}\n"))
        .map_err(|e| CoreError::io_path("写入 launcher.json.sig", &sig_path, e))?;
    Ok((json_path, sig_path))
}

/// Scans `<repo_dir>/apps/*/manifest.json` and writes `<repo_dir>/catalog.json` (plus optional `.sig`).
pub fn build_catalog(
    repo_dir: &Path,
    repo_name: &str,
    sign_key: Option<&Path>,
) -> Result<(PathBuf, usize), CoreError> {
    let _guard = lock_package_writes(repo_dir)?;
    let mut apps = Vec::new();
    let apps_dir = repo_dir.join("apps");
    if apps_dir.is_dir() {
        let metadata = fs::symlink_metadata(&apps_dir)
            .map_err(|e| CoreError::io_path("读取 apps 目录信息", &apps_dir, e))?;
        reject_link(&apps_dir, &metadata)?;
        let mut dirs: Vec<PathBuf> = fs::read_dir(&apps_dir)
            .map_err(|e| CoreError::io_path("读取 apps 目录", &apps_dir, e))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| CoreError::io_path("读取应用目录项", &apps_dir, e))?;
        dirs.retain(|path| path.is_dir());
        dirs.sort();

        for dir in dirs {
            let metadata =
                fs::symlink_metadata(&dir).map_err(|e| CoreError::io_path("读取仓库应用目录", &dir, e))?;
            reject_link(&dir, &metadata)?;
            let manifest_path = dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            let metadata = fs::symlink_metadata(&manifest_path)
                .map_err(|e| CoreError::io_path("读取应用清单信息", &manifest_path, e))?;
            reject_link(&manifest_path, &metadata)?;
            let bytes = fs::read(&manifest_path)
                .map_err(|e| CoreError::io_path("读取应用清单", &manifest_path, e))?;
            let parsed = AppManifest::from_json_bytes(&bytes)?;
            let folder_name = dir
                .file_name()
                .ok_or_else(|| CoreError::InstallFailed("应用目录缺少名称".into()))?
                .to_string_lossy();
            validate_rel_path(&format!("apps/{folder_name}/manifest.json"))?;
            let manifest_sha256 = sha256_hex(&bytes);
            let snapshot_name = format!("manifest-{manifest_sha256}.json");
            let snapshot_path = dir.join(&snapshot_name);
            // Catalogs reference immutable manifests so a failed later publish leaves
            // the previous catalog and all its artifact checksums usable.
            if fs::read(&snapshot_path).ok().as_ref() != Some(&bytes) {
                write_atomic(&snapshot_path, &bytes)?;
            }
            let rel_manifest = format!("apps/{folder_name}/{snapshot_name}");
            let icon_file = dir.join("icon.png");
            if !icon_file.is_file()
                && let AppManifest::Portable(p) = &parsed
                && let Some(rel) = p.releases.first()
                && rel.artifact.format == ArtifactFormat::RawExe
                && let Some(png_bytes) = drydock_win::extract_file_icon_png(&dir.join(&rel.artifact.url))
            {
                let _ = write_atomic(&icon_file, &png_bytes);
            }
            let icon = if icon_file.is_file() {
                Some(format!("apps/{folder_name}/icon.png"))
            } else {
                None
            };

            let (kind, category, summary, tags) = match &parsed {
                AppManifest::UnityEditor(u) => (
                    AppKind::UnityEditor,
                    "Engine".to_owned(),
                    format!("Unity {} 编辑器及官方构建模块", u.version),
                    vec!["unity".to_owned(), "engine".to_owned()],
                ),
                AppManifest::Portable(p) => (
                    AppKind::Portable,
                    p.category.clone().unwrap_or_else(|| "Tools".to_owned()),
                    p.summary.clone().unwrap_or_default(),
                    p.tags.clone(),
                ),
                AppManifest::Installer(_) => (
                    AppKind::Installer,
                    "Runtime".to_owned(),
                    String::new(),
                    Vec::new(),
                ),
            };

            apps.push(CatalogAppSummary {
                id: parsed.id().to_owned(),
                name: parsed.name().to_owned(),
                kind,
                category,
                latest_version: parsed.latest_version().to_owned(),
                summary,
                icon,
                manifest: rel_manifest,
                manifest_sha256: Some(manifest_sha256),
                tags,
            });
        }
    }

    let launcher_json = repo_dir.join("launcher/launcher.json");
    let launcher = if launcher_json.is_file() {
        let bytes = fs::read(&launcher_json)
            .map_err(|e| CoreError::io_path("读取 launcher.json", &launcher_json, e))?;
        let sig = if repo_dir.join("launcher/launcher.json.sig").is_file() {
            Some("launcher/launcher.json.sig".to_owned())
        } else {
            None
        };
        Some(LauncherPointer {
            manifest: "launcher/launcher.json".to_owned(),
            signature: sig,
            sha256: Some(sha256_hex(&bytes)),
        })
    } else {
        None
    };

    let count = apps.len();
    let catalog = Catalog {
        schema_version: CURRENT_SCHEMA_VERSION,
        repo_name: repo_name.to_owned(),
        generated_at: Utc::now(),
        launcher,
        apps,
    };

    catalog.validate()?;
    let bytes = serde_json::to_vec_pretty(&catalog)?;
    Catalog::from_json_bytes(&bytes)?;
    let out_path = repo_dir.join("catalog.json");
    if let Some(key_path) = sign_key {
        let secret = fs::read_to_string(key_path).map_err(|e| CoreError::io_path("读取私钥", key_path, e))?;
        let sig = sign_bytes_base64(&secret, &bytes)?;
        write_atomic(&repo_dir.join("catalog.json.sig"), format!("{sig}\n").as_bytes())?;
    }
    write_atomic(&out_path, &bytes)?;
    Ok((out_path, count))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::{Arc, Barrier};

    use tempfile::TempDir;

    use super::*;

    fn directory_options(root: &Path) -> PortablePackOptions {
        let input = root.join("installed");
        fs::create_dir_all(input.join("bin")).unwrap();
        fs::create_dir_all(input.join("empty")).unwrap();
        fs::write(input.join("bin/app.exe"), b"executable").unwrap();
        fs::write(input.join("settings.json"), b"settings").unwrap();
        PortablePackOptions {
            id: "test-app".into(),
            name: "Test application".into(),
            version: "1.0.0".into(),
            input,
            entrypoint: Some("bin/app.exe".into()),
            subdir: None,
            category: None,
            summary: None,
            tags: Vec::new(),
            out_dir: root.join("repo/apps/test-app"),
            notes: "Test release".into(),
        }
    }

    fn read_portable(path: &Path) -> PortableManifest {
        match AppManifest::from_json_bytes(&fs::read(path).unwrap()).unwrap() {
            AppManifest::Portable(manifest) => manifest,
            _ => panic!("expected portable manifest"),
        }
    }

    #[test]
    fn directory_pack_preserves_source_and_uses_safe_relative_zip_paths() {
        let dir = TempDir::new().unwrap();
        let opts = directory_options(dir.path());
        let manifest_path = pack_portable(&opts).unwrap();
        let manifest = read_portable(&manifest_path);
        let artifact = &manifest.releases[0].artifact;
        assert_eq!(artifact.format, ArtifactFormat::Zip);
        assert_eq!(manifest.entrypoint, "bin/app.exe");
        assert_eq!(
            compute_file_sha256(&opts.out_dir.join(&artifact.url)).unwrap(),
            artifact.sha256
        );
        let mut zip = zip::ZipArchive::new(File::open(opts.out_dir.join(&artifact.url)).unwrap()).unwrap();
        let mut names = zip.file_names().map(str::to_owned).collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["bin/", "bin/app.exe", "empty/", "settings.json"]);
        let mut contents = String::new();
        zip.by_name("bin/app.exe")
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "executable");
        assert_eq!(fs::read(opts.input.join("settings.json")).unwrap(), b"settings");
    }

    #[test]
    fn subsequent_versions_and_repeat_packages_keep_existing_artifacts() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        let manifest_path = pack_portable(&opts).unwrap();
        let original = read_portable(&manifest_path).releases[0].artifact.clone();
        let original_bytes = fs::read(opts.out_dir.join(&original.url)).unwrap();
        opts.version = "2.0.0".into();
        fs::write(opts.input.join("bin/app.exe"), b"new executable").unwrap();
        pack_portable(&opts).unwrap();
        pack_portable(&opts).unwrap();
        let manifest = read_portable(&manifest_path);
        assert_eq!(
            manifest
                .releases
                .iter()
                .map(|release| release.version.as_str())
                .collect::<Vec<_>>(),
            ["2.0.0", "1.0.0"]
        );
        assert_eq!(
            fs::read(opts.out_dir.join(&original.url)).unwrap(),
            original_bytes
        );
        assert_ne!(manifest.releases[0].artifact.url, original.url);
        opts.version = "0.9.0".into();
        pack_portable(&opts).unwrap();
        assert_eq!(read_portable(&manifest_path).releases[0].version, "2.0.0");
    }

    #[test]
    fn older_installed_export_retains_latest_release_metadata() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        let path = pack_portable(&opts).unwrap();
        let mut older_manifest = read_portable(&path);
        older_manifest.name = "Old application".into();
        older_manifest.default_args = vec!["--old".into()];
        opts.version = "2.0.0".into();
        opts.name = "Current application".into();
        opts.entrypoint = Some("bin/new-app.exe".into());
        fs::write(opts.input.join("bin/new-app.exe"), b"new executable").unwrap();
        pack_portable(&opts).unwrap();
        let before = read_portable(&path);
        pack_installed_app(&InstalledAppPackOptions {
            manifest: older_manifest.clone(),
            version: "1.0.0".into(),
            input_dir: opts.input.clone(),
            out_dir: opts.out_dir.clone(),
        })
        .unwrap();
        let after = read_portable(&path);
        assert_eq!(after.name, before.name);
        assert_eq!(after.entrypoint, "bin/new-app.exe");
        assert_eq!(after.default_args, before.default_args);
        assert_eq!(after.releases[0].version, "2.0.0");
        assert_eq!(after.releases.len(), 2);
        // An equal or newer version can intentionally replace application metadata.
        pack_installed_app(&InstalledAppPackOptions {
            manifest: older_manifest,
            version: "2.0.0".into(),
            input_dir: opts.input.clone(),
            out_dir: opts.out_dir.clone(),
        })
        .unwrap();
        let equal = read_portable(&path);
        assert_eq!(equal.name, "Old application");
        assert_eq!(equal.entrypoint, "bin/app.exe");
        assert_eq!(equal.default_args, ["--old"]);
    }

    #[test]
    fn regular_portable_update_preserves_settings_without_option_fields() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        let path = pack_portable(&opts).unwrap();
        let mut custom = read_portable(&path);
        custom.allow_custom_dir = false;
        custom.default_args = vec!["--profile".into(), "production".into()];
        custom.env.insert("APP_MODE".into(), "production".into());
        custom.keep_paths = vec!["settings.json".into()];
        custom.create_desktop_shortcut = true;
        custom.create_start_menu_shortcut = false;
        write_atomic(
            &path,
            &serde_json::to_vec_pretty(&AppManifest::Portable(custom.clone())).unwrap(),
        )
        .unwrap();
        opts.version = "2.0.0".into();
        opts.name = "Updated name".into();
        pack_portable(&opts).unwrap();
        let updated = read_portable(&path);
        assert_eq!(updated.name, "Updated name");
        assert_eq!(updated.allow_custom_dir, custom.allow_custom_dir);
        assert_eq!(updated.default_args, custom.default_args);
        assert_eq!(updated.env, custom.env);
        assert_eq!(updated.keep_paths, custom.keep_paths);
        assert_eq!(updated.create_desktop_shortcut, custom.create_desktop_shortcut);
        assert_eq!(
            updated.create_start_menu_shortcut,
            custom.create_start_menu_shortcut
        );
    }

    #[test]
    fn installed_app_pack_uses_the_same_safe_directory_publishing() {
        let dir = TempDir::new().unwrap();
        let opts = directory_options(dir.path());
        let path = pack_portable(&opts).unwrap();
        let manifest = read_portable(&path);
        let target = dir.path().join("other-repo/apps/test-app");
        let exported = pack_installed_app(&InstalledAppPackOptions {
            manifest,
            version: "1.0.0".into(),
            input_dir: opts.input.clone(),
            out_dir: target.clone(),
        })
        .unwrap();
        assert_eq!(read_portable(&exported).releases[0].version, "1.0.0");
        assert!(opts.input.join("bin/app.exe").is_file());
    }

    #[test]
    fn invalid_directory_inputs_leave_published_files_unchanged() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        let path = pack_portable(&opts).unwrap();
        let original = fs::read(&path).unwrap();
        for entrypoint in [
            "../outside.exe",
            "/absolute.exe",
            "C:/app.exe",
            "bin/missing.exe",
            "bin/app.exe:other",
        ] {
            opts.entrypoint = Some(entrypoint.into());
            assert!(pack_portable(&opts).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
        }
        opts.entrypoint = None;
        assert!(pack_portable(&opts).is_err());
        opts.entrypoint = Some("bin/app.exe".into());
        opts.version = "../bad".into();
        assert!(pack_portable(&opts).is_err());
        opts.version = "2.0.0".into();
        opts.out_dir = opts.input.join("nested/repository");
        assert!(pack_portable(&opts).is_err());
        assert!(!opts.out_dir.exists());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn catalog_failure_preserves_previous_immutable_manifest_and_artifact() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        pack_portable(&opts).unwrap();
        let repo = dir.path().join("repo");
        let (catalog_path, _) = build_catalog(&repo, "Test repository", None).unwrap();
        let original_catalog = fs::read(&catalog_path).unwrap();
        let catalog = Catalog::from_json_bytes(&original_catalog).unwrap();
        let original_manifest_path = repo.join(&catalog.apps[0].manifest);
        let original_manifest = fs::read(&original_manifest_path).unwrap();
        let original_artifact = read_portable(&original_manifest_path).releases[0]
            .artifact
            .clone();
        opts.version = "2.0.0".into();
        fs::write(opts.input.join("bin/app.exe"), b"changed").unwrap();
        pack_portable(&opts).unwrap();
        let broken = repo.join("apps/zz-broken");
        fs::create_dir(&broken).unwrap();
        fs::write(broken.join("manifest.json"), b"broken json").unwrap();
        assert!(build_catalog(&repo, "Test repository", None).is_err());
        assert_eq!(fs::read(&catalog_path).unwrap(), original_catalog);
        assert_eq!(fs::read(&original_manifest_path).unwrap(), original_manifest);
        assert_eq!(
            compute_file_sha256(&opts.out_dir.join(&original_artifact.url)).unwrap(),
            original_artifact.sha256
        );
    }

    #[test]
    fn concurrent_publishes_preserve_both_releases() {
        let dir = TempDir::new().unwrap();
        let opts = directory_options(dir.path());
        let barrier = Arc::new(Barrier::new(2));
        let workers = ["1.0.0", "2.0.0"]
            .into_iter()
            .map(|version| {
                let mut opts = opts.clone();
                let barrier = Arc::clone(&barrier);
                opts.version = version.into();
                std::thread::spawn(move || {
                    barrier.wait();
                    pack_portable(&opts).unwrap();
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(
            read_portable(&opts.out_dir.join("manifest.json")).releases.len(),
            2
        );
    }

    #[test]
    fn failed_manifest_commit_keeps_existing_manifest_and_release_usable() {
        let dir = TempDir::new().unwrap();
        let mut opts = directory_options(dir.path());
        let path = pack_portable(&opts).unwrap();
        let original = fs::read(&path).unwrap();
        let original_release = read_portable(&path).releases[0].artifact.clone();
        let repo = dir.path().join("repo");
        let (catalog_path, _) = build_catalog(&repo, "Test repository", None).unwrap();
        let original_catalog = fs::read(&catalog_path).unwrap();
        // Force write_atomic's staging creation to fail after the new ZIP is ready.
        fs::create_dir(path.with_extension("tmp")).unwrap();
        opts.version = "2.0.0".into();
        fs::write(opts.input.join("bin/app.exe"), b"new version").unwrap();
        assert!(pack_portable(&opts).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&catalog_path).unwrap(), original_catalog);
        assert_eq!(
            compute_file_sha256(&opts.out_dir.join(&original_release.url)).unwrap(),
            original_release.sha256
        );
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_rejected_without_changing_published_manifest() {
        use std::os::windows::process::CommandExt;

        let dir = TempDir::new().unwrap();
        let opts = directory_options(dir.path());
        let manifest = pack_portable(&opts).unwrap();
        let original = fs::read(&manifest).unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("private.txt"), b"outside").unwrap();
        let junction = opts.input.join("linked");
        let result = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(pack_portable(&opts).is_err());
        assert_eq!(fs::read(&manifest).unwrap(), original);
        fs::remove_dir(&junction).unwrap();
    }
}
