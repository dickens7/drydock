use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use drydock_manifest::{
    AppKind, AppManifest, Artifact, ArtifactFormat, CURRENT_SCHEMA_VERSION, Catalog, CatalogAppSummary,
    ChannelRelease, LauncherManifest, LauncherPointer, PlatformBundle, PortableManifest, PortableRelease,
    SignedArtifact, SignedKeypair, UnityBasePackage, UnityEditorManifest, UnityInstallSpec, UnityModule,
    sha256_hex, sign_bytes_base64, sign_sha256_hex_base64, validate_app_id,
};
use semver::Version;

use crate::archive::compute_file_sha256;
use crate::error::CoreError;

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
    fs::write(&sig_path, format!("{sig}\n")).map_err(|e| CoreError::io_path("写入签名文件", &sig_path, e))?;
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

/// Copies a standalone `.exe` / `.zip` / `.tar.zst` into `out_dir` and generates `manifest.json`.
pub fn pack_portable(opts: &PortablePackOptions) -> Result<PathBuf, CoreError> {
    validate_app_id(&opts.id)?;
    let format = detect_portable_format(&opts.input)?;
    let filename = opts
        .input
        .file_name()
        .ok_or_else(|| CoreError::InstallFailed("输入文件缺少文件名".into()))?
        .to_string_lossy()
        .into_owned();

    fs::create_dir_all(&opts.out_dir).map_err(|e| CoreError::io_path("创建输出目录", &opts.out_dir, e))?;
    let dest_artifact = opts.out_dir.join(&filename);
    if opts.input.canonicalize().ok() != dest_artifact.canonicalize().ok() {
        fs::copy(&opts.input, &dest_artifact)
            .map_err(|e| CoreError::io_path("复制应用包", &dest_artifact, e))?;
    }

    let icon_out = opts.out_dir.join("icon.png");
    if format == ArtifactFormat::RawExe
        && !icon_out.is_file()
        && let Some(png_bytes) = drydock_win::extract_file_icon_png(&dest_artifact)
    {
        let _ = fs::write(&icon_out, png_bytes);
    }

    let size = fs::metadata(&dest_artifact)
        .map_err(|e| CoreError::io_path("读取文件大小", &dest_artifact, e))?
        .len();
    let sha256 = compute_file_sha256(&dest_artifact)?;
    let entrypoint = opts
        .entrypoint
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if format == ArtifactFormat::RawExe {
                filename.clone()
            } else {
                format!("{}.exe", opts.id)
            }
        });

    let manifest = AppManifest::Portable(PortableManifest {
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
        releases: vec![PortableRelease {
            version: opts.version.clone(),
            published_at: Utc::now(),
            release_notes: opts.notes.clone(),
            artifact: Artifact {
                url: filename,
                format,
                size,
                uncompressed_size: None,
                sha256,
            },
            strip_components: 0,
        }],
    });

    let out_manifest = opts.out_dir.join("manifest.json");
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    fs::write(&out_manifest, bytes)
        .map_err(|e| CoreError::io_path("写入 manifest.json", &out_manifest, e))?;
    Ok(out_manifest)
}

/// Scans a directory containing official Unity NSIS `.exe` installers & Android SDK/NDK/JDK
/// archives and writes `manifest.json`.
pub fn pack_unity(version: &str, changeset: Option<String>, dir: &Path) -> Result<PathBuf, CoreError> {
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
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    fs::write(&out_manifest, bytes)
        .map_err(|e| CoreError::io_path("写入 Unity manifest.json", &out_manifest, e))?;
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
    let mut apps = Vec::new();
    let apps_dir = repo_dir.join("apps");
    if apps_dir.is_dir() {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&apps_dir)
            .map_err(|e| CoreError::io_path("读取 apps 目录", &apps_dir, e))?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            let manifest_path = dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            let bytes = fs::read(&manifest_path)
                .map_err(|e| CoreError::io_path("读取应用清单", &manifest_path, e))?;
            let parsed = AppManifest::from_json_bytes(&bytes)?;
            let folder_name = dir
                .file_name()
                .ok_or_else(|| CoreError::InstallFailed("应用目录缺少名称".into()))?
                .to_string_lossy();
            let rel_manifest = format!("apps/{folder_name}/manifest.json");
            let icon_file = dir.join("icon.png");
            if !icon_file.is_file()
                && let AppManifest::Portable(p) = &parsed
                && let Some(rel) = p.releases.first()
                && rel.artifact.format == ArtifactFormat::RawExe
                && let Some(png_bytes) = drydock_win::extract_file_icon_png(&dir.join(&rel.artifact.url))
            {
                let _ = fs::write(&icon_file, png_bytes);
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
                manifest_sha256: Some(sha256_hex(&bytes)),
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

    fs::create_dir_all(repo_dir).map_err(|e| CoreError::io_path("创建仓库目录", repo_dir, e))?;
    let bytes = serde_json::to_vec_pretty(&catalog)?;
    let out_path = repo_dir.join("catalog.json");
    fs::write(&out_path, &bytes).map_err(|e| CoreError::io_path("写入 catalog.json", &out_path, e))?;

    if let Some(key_path) = sign_key {
        sign_file(key_path, &out_path)?;
    }
    Ok((out_path, count))
}
