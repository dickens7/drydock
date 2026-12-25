//! Metadata-only discovery shared by Unity publication and legacy manifest generation.
//! This never opens installers/archives, hashes payloads, or executes bundled scripts.
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::CoreError;
use drydock_manifest::{ArtifactFormat, UnityInstallSpec, validate_app_id, validate_rel_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnityModuleCandidate {
    pub id: String,
    pub name: String,
    pub relative_path: String,
    pub size: u64,
    pub format: ArtifactFormat,
    pub install: UnityInstallSpec,
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnityPackageScan {
    pub version: String,
    pub editor_relative_path: String,
    pub editor_size: u64,
    pub modules: Vec<UnityModuleCandidate>,
    /// Package-looking files must never silently disappear from the install manifest.
    pub unrecognized_files: Vec<String>,
    pub auxiliary_files: Vec<String>,
    pub warnings: Vec<String>,
}

impl UnityPackageScan {
    pub fn ensure_publishable(&self) -> Result<(), CoreError> {
        if !self.unrecognized_files.is_empty() {
            return Err(invalid(format!(
                "以下文件尚无可靠的 Windows 安装规则，已停止发布，避免遗漏模块：\n{}\n请检查文件名、平台和压缩格式；不要仅重建索引。",
                self.unrecognized_files.join("\n")
            )));
        }
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InstallFailed(message.into())
}

fn nsis_spec() -> UnityInstallSpec {
    UnityInstallSpec::NsisInstaller {
        requires_elevation: true,
        silent_args: vec!["/S".into()],
        dir_flag_prefix: "/D=".into(),
        success_exit_codes: vec![0],
    }
}

fn version_is_valid(version: &str) -> bool {
    let mut parts = version.split('.');
    let (Some(major), Some(minor), Some(release), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(split) = release.find(|c: char| !c.is_ascii_digit()) else {
        return false;
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    digits(major)
        && digits(minor)
        && digits(&release[..split])
        && release
            .as_bytes()
            .get(split)
            .is_some_and(|c| matches!(c, b'a' | b'b' | b'f' | b'p'))
        && digits(&release[split + 1..])
}

fn editor_version(filename: &str) -> Option<String> {
    let lower = filename.to_ascii_lowercase();
    lower
        .strip_prefix("unitysetup64-")?
        .strip_suffix(".exe")
        .map(str::to_owned)
}

fn module_label(token: &str) -> String {
    match token {
        "android" => "Android Build Support".into(),
        "ios" => "iOS Build Support".into(),
        "tvos" => "tvOS Build Support".into(),
        "visionos" => "visionOS Build Support".into(),
        "web" | "webgl" => "Web Build Support (WebGL)".into(),
        "universal-windows-platform" | "uwp" => "Universal Windows Platform Build Support".into(),
        _ => {
            let tokens = token
                .split('-')
                .map(|part| match part {
                    "windows" => "Windows".to_owned(),
                    "linux" => "Linux".to_owned(),
                    "mac" | "macos" | "osx" => "Mac".to_owned(),
                    "il2cpp" => "IL2CPP".to_owned(),
                    "mono" => "Mono".to_owned(),
                    "coreclr" => "CoreCLR".to_owned(),
                    "server" => "Dedicated Server".to_owned(),
                    _ => part.to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!("{tokens} Build Support")
        }
    }
}

/// Parse the full Windows component-installer family, not an Android/iOS allowlist.
/// The platform/backend token remains distinct, including Mono/IL2CPP/CoreCLR/Server.
fn classify(relative: &str, size: u64, version: &str) -> Result<Option<UnityModuleCandidate>, CoreError> {
    let filename = relative
        .rsplit('/')
        .next()
        .unwrap_or(relative)
        .to_ascii_lowercase();
    if let Some(stem) = filename
        .strip_prefix("unitysetup-")
        .and_then(|s| s.strip_suffix(".exe"))
        && let Some((token, component_version)) = stem.rsplit_once("-support-for-editor-")
    {
        if component_version != version {
            return Err(invalid(format!(
                "组件版本与编辑器 {version} 不一致：{relative}（{component_version}）"
            )));
        }
        if token.is_empty()
            || token.split('-').any(str::is_empty)
            || !token
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(invalid(format!(
                "组件名称不符合 Unity 安装器命名格式：{relative}"
            )));
        }
        let id = match token {
            "web" => "webgl",
            "uwp" => "universal-windows-platform",
            _ => token,
        };
        validate_app_id(id)?;
        return Ok(Some(UnityModuleCandidate {
            id: id.into(),
            name: module_label(token),
            relative_path: relative.into(),
            size,
            format: ArtifactFormat::Exe,
            install: nsis_spec(),
            depends_on: vec![],
        }));
    }
    let format = if filename.ends_with(".zip") {
        ArtifactFormat::Zip
    } else if filename.ends_with(".tar.zst") {
        ArtifactFormat::TarZst
    } else {
        return Ok(None);
    };
    // These existing archive-layout rules are deliberately narrow. Unknown ZIPs
    // must be reviewed instead of being assigned an invented extraction target.
    let android = "Editor/Data/PlaybackEngines/AndroidPlayer";
    let (id, name, destination, strip_components) = if filename.starts_with("android-ndk-") {
        ("android-ndk", "Android NDK", format!("{android}/NDK"), 1)
    } else if filename.starts_with("open-jdk-") || filename.starts_with("openjdk-") {
        ("android-open-jdk", "OpenJDK", format!("{android}/OpenJDK"), 1)
    } else if filename.starts_with("commandlinetools-") {
        (
            "android-command-line-tools",
            "Android Command-line Tools",
            format!("{android}/SDK/cmdline-tools/latest"),
            1,
        )
    } else {
        return Ok(None);
    };
    Ok(Some(UnityModuleCandidate {
        id: id.into(),
        name: name.into(),
        relative_path: relative.into(),
        size,
        format,
        install: UnityInstallSpec::Archive {
            extract_to: destination,
            strip_components,
        },
        depends_on: vec!["android".into()],
    }))
}

fn collect_files(
    root: &Path,
    directory: &Path,
    depth: usize,
    files: &mut Vec<(String, u64)>,
) -> Result<(), CoreError> {
    if depth > 12 || files.len() > 100_000 {
        return Err(invalid("Unity 包目录过深或文件数量过多。"));
    }
    let metadata = fs::symlink_metadata(directory)?;
    super::reject_link(directory, &metadata)?;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        super::reject_link(&path, &metadata)?;
        if metadata.is_dir() {
            collect_files(root, &path, depth + 1, files)?;
        } else if metadata.is_file() {
            let relative = path.strip_prefix(root).map_err(|e| invalid(e.to_string()))?;
            let relative = relative
                .to_str()
                .ok_or_else(|| invalid("Unity 包文件名必须为 Unicode。"))?
                .replace('\\', "/");
            files.push((validate_rel_path(&relative)?, metadata.len()));
        } else {
            return Err(invalid(format!("不支持的文件类型：{}", path.display())));
        }
    }
    Ok(())
}

/// Inspect only names, directory structure and file sizes. Supports the structured
/// 01/02 layout (including nested platform folders) and the legacy flat layout.
pub fn scan_unity_package(source: &Path) -> Result<UnityPackageScan, CoreError> {
    let metadata = fs::symlink_metadata(source)?;
    super::reject_link(source, &metadata)?;
    if !metadata.is_dir() {
        return Err(invalid("请选择 Unity 原始包根目录，不是单个安装器。"));
    }
    let mut files = Vec::new();
    let structured = source.join("01-编辑器").exists();
    if structured {
        collect_files(source, &source.join("01-编辑器"), 0, &mut files)?;
        if source.join("02-平台模块").exists() {
            collect_files(source, &source.join("02-平台模块"), 0, &mut files)?;
        }
    } else {
        // Do not descend into auxiliary scripts/activation resources in flat mode.
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            super::reject_link(&entry.path(), &metadata)?;
            if metadata.is_file() {
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid("Unity 包文件名必须为 Unicode。"))?;
                files.push((validate_rel_path(&name)?, metadata.len()));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let editors: Vec<_> = files
        .iter()
        .filter_map(|(path, size)| {
            let filename = path.rsplit('/').next().unwrap_or(path);
            let is_editor_location = !structured || path.starts_with("01-编辑器/");
            is_editor_location
                .then(|| editor_version(filename))
                .flatten()
                .map(|version| (path.clone(), *size, version))
        })
        .collect();
    if editors.len() != 1 {
        return Err(invalid(format!(
            "需要且只能有一个 UnitySetup64-<版本>.exe，当前找到 {} 个。请选择包含 01-编辑器 和 02-平台模块 的父目录。",
            editors.len()
        )));
    }
    let (editor_relative_path, editor_size, version) = editors[0].clone();
    if !version_is_valid(&version) {
        return Err(invalid(format!("主安装器的版本号无效：{version}")));
    }
    let mut result = UnityPackageScan {
        version: version.clone(),
        editor_relative_path: editor_relative_path.clone(),
        editor_size,
        modules: Vec::new(),
        unrecognized_files: Vec::new(),
        auxiliary_files: Vec::new(),
        warnings: Vec::new(),
    };
    let mut ids = BTreeMap::new();
    for (relative, size) in files {
        if relative == editor_relative_path {
            continue;
        }
        if structured && !relative.starts_with("02-平台模块/") {
            result.auxiliary_files.push(relative);
            continue;
        }
        if let Some(module) = classify(&relative, size, &version)? {
            if let Some(previous) = ids.insert(module.id.clone(), relative.clone()) {
                return Err(invalid(format!(
                    "同一模块存在多个包，不能任意选择：{}\n{}\n{}",
                    module.id, previous, relative
                )));
            }
            result.modules.push(module);
        } else {
            let lower = relative.to_ascii_lowercase();
            if [
                ".exe",
                ".msi",
                ".zip",
                ".tar.zst",
                ".tar.xz",
                ".tar.gz",
                ".7z",
                ".pkg",
                ".dmg",
                ".part",
                ".partial",
                ".tmp",
                ".crdownload",
            ]
            .iter()
            .any(|extension| lower.ends_with(extension))
            {
                result.unrecognized_files.push(relative);
            } else {
                result.auxiliary_files.push(relative);
            }
        }
    }
    for module in &result.modules {
        for dependency in &module.depends_on {
            if !ids.contains_key(dependency) {
                return Err(invalid(format!(
                    "{} 缺少依赖模块 {dependency}；请补齐对应安装器。",
                    module.relative_path
                )));
            }
        }
        if matches!(module.install, UnityInstallSpec::Archive { .. }) {
            result.warnings.push(format!(
                "{}：仅根据文件名识别，未检查压缩包内部目录；沿用已配置的解压规则。",
                module.relative_path
            ));
        }
    }
    if !ids.contains_key("android") {
        result
            .warnings
            .push("未提供 Android Support；可以发布仅编辑器或其他平台，不再强制要求 Android。".into());
    }
    Ok(result)
}
