#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::{Parser, Subcommand};
use drydock_core::compute_file_sha256;
use drydock_manifest::{
    AppKind, AppManifest, Artifact, ArtifactFormat, CURRENT_SCHEMA_VERSION, Catalog, CatalogAppSummary,
    ChannelRelease, LauncherManifest, LauncherPointer, PlatformBundle, PortableManifest, PortableRelease,
    SignedArtifact, SignedKeypair, UnityBasePackage, UnityEditorManifest, UnityInstallSpec, UnityModule,
    sha256_hex, sign_bytes_base64, sign_sha256_hex_base64, validate_app_id,
};
use semver::Version;

#[derive(Parser)]
#[command(
    name = "drydock-pack",
    about = "Drydock repository packager, manifest generator, and Ed25519 signing tool"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate a new Ed25519 release signing keypair
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Produce a detached `<file>.sig` Ed25519 signature for any file
    Sign {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        file: PathBuf,
    },
    /// Generate `manifest.json` for a standalone `.exe` or `.zip`/`.tar.zst` portable app
    Portable {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        /// Path to `.exe`, `.zip`, or `.tar.zst` artifact
        #[arg(long)]
        input: PathBuf,
        /// Target executable name once installed (defaults to input filename for `.exe`)
        #[arg(long)]
        entrypoint: Option<String>,
        /// Relative default subdirectory under install root (defaults to `Tools/<id>`)
        #[arg(long)]
        subdir: Option<String>,
        /// Output app directory inside the repo (e.g. `./repo/apps/shader-checker`)
        #[arg(long)]
        out: PathBuf,
        /// Release notes text
        #[arg(long, default_value = "")]
        notes: String,
    },
    /// Scan a folder containing official Unity NSIS `.exe` installers & SDK/NDK/JDK `.zip`s
    /// and generate `manifest.json`
    Unity {
        #[arg(long)]
        version: String,
        #[arg(long)]
        changeset: Option<String>,
        /// Folder containing official UnitySetup64*.exe and module files
        #[arg(long)]
        dir: PathBuf,
    },
    /// Generate signed `launcher.json` + `launcher.json.sig` for self-updates
    Launcher {
        #[arg(long)]
        version: String,
        #[arg(long, default_value = "stable")]
        channel: String,
        #[arg(long, default_value = "windows-x86_64")]
        platform: String,
        #[arg(long)]
        launcher_exe: PathBuf,
        #[arg(long)]
        helper_exe: Option<PathBuf>,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        mandatory: bool,
        #[arg(long, default_value = "")]
        notes: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Scan `<repo-dir>/apps/*/manifest.json` and write `<repo-dir>/catalog.json`
    Catalog {
        #[arg(long)]
        repo_dir: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        sign_key: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Keygen { out } => cmd_keygen(&out),
        Cmd::Sign { key, file } => cmd_sign(&key, &file),
        Cmd::Portable {
            id,
            name,
            version,
            input,
            entrypoint,
            subdir,
            out,
            notes,
        } => cmd_portable(PortableOpts {
            id,
            name,
            version,
            input,
            entrypoint,
            subdir,
            out,
            notes,
        }),
        Cmd::Unity {
            version,
            changeset,
            dir,
        } => cmd_unity(&version, changeset, &dir),
        Cmd::Launcher {
            version,
            channel,
            platform,
            launcher_exe,
            helper_exe,
            key,
            mandatory,
            notes,
            out,
        } => cmd_launcher(LauncherOpts {
            version,
            channel,
            platform,
            launcher_exe,
            helper_exe,
            key,
            mandatory,
            notes,
            out,
        }),
        Cmd::Catalog {
            repo_dir,
            name,
            sign_key,
        } => cmd_catalog(&repo_dir, &name, sign_key.as_deref()),
    }
}

struct PortableOpts {
    id: String,
    name: String,
    version: String,
    input: PathBuf,
    entrypoint: Option<String>,
    subdir: Option<String>,
    out: PathBuf,
    notes: String,
}

struct LauncherOpts {
    version: String,
    channel: String,
    platform: String,
    launcher_exe: PathBuf,
    helper_exe: Option<PathBuf>,
    key: PathBuf,
    mandatory: bool,
    notes: String,
    out: PathBuf,
}

fn cmd_keygen(out: &Path) -> Result<()> {
    fs::create_dir_all(out)?;
    let kp = SignedKeypair::generate();
    let priv_path = out.join("drydock-release.key");
    let pub_path = out.join("drydock-release.pub");
    fs::write(&priv_path, format!("{}\n", kp.secret_key_base64))?;
    fs::write(&pub_path, format!("{}\n", kp.public_key_base64))?;

    println!("Generated Ed25519 keypair:");
    println!("  Private key (KEEP SECRET): {}", priv_path.display());
    println!("  Public key:                {}", pub_path.display());
    println!(
        "  Rust const EMBEDDED_UPDATE_PUBLIC_KEY: [u8; 32] = {:?};",
        kp.public_key_bytes
    );
    Ok(())
}

fn cmd_sign(key_path: &Path, file: &Path) -> Result<()> {
    let secret = fs::read_to_string(key_path)
        .with_context(|| format!("failed to read private key `{}`", key_path.display()))?;
    let payload = fs::read(file).with_context(|| format!("failed to read target `{}`", file.display()))?;
    let sig = sign_bytes_base64(&secret, &payload)?;
    let sig_path = PathBuf::from(format!("{}.sig", file.display()));
    fs::write(&sig_path, format!("{sig}\n"))?;
    println!("Wrote signature to {}", sig_path.display());
    Ok(())
}

fn detect_portable_format(path: &Path) -> Result<ArtifactFormat> {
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
        bail!("unsupported portable input `{lower}`; expected .exe, .zip, or .tar.zst");
    }
}

fn cmd_portable(opts: PortableOpts) -> Result<()> {
    validate_app_id(&opts.id)?;
    let format = detect_portable_format(&opts.input)?;
    let filename = opts
        .input
        .file_name()
        .context("input file has no filename")?
        .to_string_lossy()
        .into_owned();

    fs::create_dir_all(&opts.out)?;
    let dest_artifact = opts.out.join(&filename);
    if opts.input.canonicalize().ok() != dest_artifact.canonicalize().ok() {
        fs::copy(&opts.input, &dest_artifact)?;
    }

    let size = fs::metadata(&dest_artifact)?.len();
    let sha256 = compute_file_sha256(&dest_artifact)?;
    let entrypoint = opts.entrypoint.unwrap_or_else(|| {
        if format == ArtifactFormat::RawExe {
            filename.clone()
        } else {
            format!("{}.exe", opts.id)
        }
    });

    let manifest = AppManifest::Portable(PortableManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        id: opts.id.clone(),
        name: opts.name,
        default_subdir: opts.subdir.unwrap_or_else(|| format!("Tools/{}", opts.id)),
        allow_custom_dir: true,
        entrypoint,
        default_args: Vec::new(),
        env: BTreeMap::new(),
        keep_paths: Vec::new(),
        create_desktop_shortcut: false,
        create_start_menu_shortcut: true,
        releases: vec![PortableRelease {
            version: opts.version,
            published_at: Utc::now(),
            release_notes: opts.notes,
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

    let out_manifest = opts.out.join("manifest.json");
    fs::write(&out_manifest, serde_json::to_vec_pretty(&manifest)?)?;
    println!("Wrote {}", out_manifest.display());
    Ok(())
}

fn cmd_unity(version: &str, changeset: Option<String>, dir: &Path) -> Result<()> {
    let mut base_file: Option<(String, PathBuf)> = None;
    let mut modules = Vec::new();

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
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

    let (base_name, base_path) =
        base_file.context("could not find `UnitySetup64*.exe` in the provided Unity installer directory")?;

    let base_size = fs::metadata(&base_path)?.len();
    let base_sha = compute_file_sha256(&base_path)?;

    let app_id = format!("unity-{}", version.to_ascii_lowercase());
    validate_app_id(&app_id)?;

    let manifest = AppManifest::UnityEditor(UnityEditorManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        id: app_id,
        name: format!("Unity {version}"),
        version: version.to_owned(),
        changeset,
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
    fs::write(&out_manifest, serde_json::to_vec_pretty(&manifest)?)?;
    println!("Wrote Unity manifest to {}", out_manifest.display());
    Ok(())
}

fn classify_unity_module(fname: &str, path: &Path) -> Result<Option<UnityModule>> {
    let lower = fname.to_ascii_lowercase();
    let size = fs::metadata(path)?.len();

    if lower.ends_with(".exe") && lower.contains("android") {
        return Ok(Some(UnityModule {
            id: "android".to_owned(),
            name: "Android Build Support".to_owned(),
            description: "Unity 官方 Android 构建支持安装包".to_owned(),
            parent: None,
            default_selected: true,
            depends_on: vec![],
            prerequisites: vec![],
            unity_hub_id: Some("android".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format: ArtifactFormat::Exe,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::NsisInstaller {
                requires_elevation: true,
                silent_args: vec!["/S".to_owned()],
                dir_flag_prefix: "/D=".to_owned(),
                success_exit_codes: vec![0],
            },
        }));
    }

    if lower.ends_with(".exe") && lower.contains("windows") && lower.contains("il2cpp") {
        return Ok(Some(UnityModule {
            id: "windows-il2cpp".to_owned(),
            name: "Windows Build Support (IL2CPP)".to_owned(),
            description: "Unity 官方 Windows IL2CPP 构建支持安装包".to_owned(),
            parent: None,
            default_selected: true,
            depends_on: vec![],
            prerequisites: vec!["vs-build-tools-2022".to_owned()],
            unity_hub_id: Some("windows-il2cpp".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format: ArtifactFormat::Exe,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::NsisInstaller {
                requires_elevation: true,
                silent_args: vec!["/S".to_owned()],
                dir_flag_prefix: "/D=".to_owned(),
                success_exit_codes: vec![0],
            },
        }));
    }

    if lower.ends_with(".exe") && lower.contains("webgl") {
        return Ok(Some(UnityModule {
            id: "webgl".to_owned(),
            name: "WebGL Build Support".to_owned(),
            description: "Unity 官方 WebGL 构建支持安装包".to_owned(),
            parent: None,
            default_selected: false,
            depends_on: vec![],
            prerequisites: vec![],
            unity_hub_id: Some("webgl".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format: ArtifactFormat::Exe,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::NsisInstaller {
                requires_elevation: true,
                silent_args: vec!["/S".to_owned()],
                dir_flag_prefix: "/D=".to_owned(),
                success_exit_codes: vec![0],
            },
        }));
    }

    if (lower.ends_with(".zip") || lower.ends_with(".tar.zst")) && lower.contains("ndk") {
        let format = if lower.ends_with(".tar.zst") {
            ArtifactFormat::TarZst
        } else {
            ArtifactFormat::Zip
        };
        return Ok(Some(UnityModule {
            id: "android-ndk".to_owned(),
            name: "Android NDK".to_owned(),
            description: "Android NDK 离线工具包".to_owned(),
            parent: Some("android".to_owned()),
            default_selected: true,
            depends_on: vec!["android".to_owned()],
            prerequisites: vec![],
            unity_hub_id: Some("android-ndk".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::Archive {
                extract_to: "Editor/Data/PlaybackEngines/AndroidPlayer/NDK".to_owned(),
                strip_components: 1,
            },
        }));
    }

    if (lower.ends_with(".zip") || lower.ends_with(".tar.zst"))
        && (lower.contains("jdk") || lower.contains("openjdk"))
    {
        let format = if lower.ends_with(".tar.zst") {
            ArtifactFormat::TarZst
        } else {
            ArtifactFormat::Zip
        };
        return Ok(Some(UnityModule {
            id: "android-open-jdk".to_owned(),
            name: "OpenJDK".to_owned(),
            description: "Android 构建所需 OpenJDK 工具包".to_owned(),
            parent: Some("android".to_owned()),
            default_selected: true,
            depends_on: vec!["android".to_owned()],
            prerequisites: vec![],
            unity_hub_id: Some("android-open-jdk".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::Archive {
                extract_to: "Editor/Data/PlaybackEngines/AndroidPlayer/OpenJDK".to_owned(),
                strip_components: 1,
            },
        }));
    }

    if (lower.ends_with(".zip") || lower.ends_with(".tar.zst")) && lower.contains("sdk") {
        let format = if lower.ends_with(".tar.zst") {
            ArtifactFormat::TarZst
        } else {
            ArtifactFormat::Zip
        };
        return Ok(Some(UnityModule {
            id: "android-sdk".to_owned(),
            name: "Android SDK".to_owned(),
            description: "Android SDK 离线工具包".to_owned(),
            parent: Some("android".to_owned()),
            default_selected: true,
            depends_on: vec!["android".to_owned()],
            prerequisites: vec![],
            unity_hub_id: Some("android-sdk-platform-tools".to_owned()),
            artifact: Artifact {
                url: fname.to_owned(),
                format,
                size,
                uncompressed_size: None,
                sha256: compute_file_sha256(path)?,
            },
            install: UnityInstallSpec::Archive {
                extract_to: "Editor/Data/PlaybackEngines/AndroidPlayer/SDK".to_owned(),
                strip_components: 0,
            },
        }));
    }

    Ok(None)
}

fn cmd_launcher(opts: LauncherOpts) -> Result<()> {
    let version = Version::parse(&opts.version)?;
    let secret = fs::read_to_string(&opts.key)?;
    fs::create_dir_all(&opts.out)?;

    let sign_bin = |src: &Path| -> Result<SignedArtifact> {
        let fname = src
            .file_name()
            .context("binary missing filename")?
            .to_string_lossy()
            .into_owned();
        let dest = opts.out.join(&fname);
        if src.canonicalize().ok() != dest.canonicalize().ok() {
            fs::copy(src, &dest)?;
        }
        let size = fs::metadata(&dest)?.len();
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
        opts.platform,
        PlatformBundle {
            launcher: launcher_art,
            helper: helper_art,
        },
    );

    let mut channels = BTreeMap::new();
    channels.insert(
        opts.channel,
        ChannelRelease {
            version,
            published_at: Utc::now(),
            mandatory: opts.mandatory,
            min_supported_version: None,
            release_notes: opts.notes,
            platforms,
        },
    );

    let manifest = LauncherManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        channels,
    };
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    let sig = sign_bytes_base64(&secret, &bytes)?;

    let json_path = opts.out.join("launcher.json");
    let sig_path = opts.out.join("launcher.json.sig");
    fs::write(&json_path, &bytes)?;
    fs::write(&sig_path, format!("{sig}\n"))?;
    println!("Wrote {} and {}", json_path.display(), sig_path.display());
    Ok(())
}

fn cmd_catalog(repo_dir: &Path, name: &str, sign_key: Option<&Path>) -> Result<()> {
    let mut apps = Vec::new();
    let apps_dir = repo_dir.join("apps");
    if apps_dir.is_dir() {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&apps_dir)?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            let manifest_path = dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            let bytes = fs::read(&manifest_path)?;
            let parsed = AppManifest::from_json_bytes(&bytes)?;
            let folder_name = dir.file_name().context("app dir missing name")?.to_string_lossy();
            let rel_manifest = format!("apps/{folder_name}/manifest.json");
            let icon = if dir.join("icon.png").is_file() {
                Some(format!("apps/{folder_name}/icon.png"))
            } else {
                None
            };

            let (kind, category) = match &parsed {
                AppManifest::UnityEditor(_) => (AppKind::UnityEditor, "Engine".to_owned()),
                AppManifest::Portable(_) => (AppKind::Portable, "Tools".to_owned()),
                AppManifest::Installer(_) => (AppKind::Installer, "Runtime".to_owned()),
            };

            apps.push(CatalogAppSummary {
                id: parsed.id().to_owned(),
                name: parsed.name().to_owned(),
                kind,
                category,
                latest_version: parsed.latest_version().to_owned(),
                summary: String::new(),
                icon,
                manifest: rel_manifest,
                manifest_sha256: Some(sha256_hex(&bytes)),
                tags: Vec::new(),
            });
        }
    }

    let launcher_json = repo_dir.join("launcher/launcher.json");
    let launcher = if launcher_json.is_file() {
        let bytes = fs::read(&launcher_json)?;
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

    let catalog = Catalog {
        schema_version: CURRENT_SCHEMA_VERSION,
        repo_name: name.to_owned(),
        generated_at: Utc::now(),
        launcher,
        apps,
    };

    let bytes = serde_json::to_vec_pretty(&catalog)?;
    let out_path = repo_dir.join("catalog.json");
    fs::write(&out_path, &bytes)?;
    println!("Wrote {}", out_path.display());

    if let Some(key_path) = sign_key {
        cmd_sign(key_path, &out_path)?;
    }
    Ok(())
}
