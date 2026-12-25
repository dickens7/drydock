//! Read ZIP directory metadata only. Never extract or execute a candidate program.
use crate::CoreError;
use drydock_manifest::validate_rel_path;
use std::{collections::BTreeSet, fs::File, path::Path};

const MAX_ENTRIES: usize = 100_000;
const MAX_EXECUTABLES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipLayout {
    /// Original archive-relative EXE names, before removing directory components.
    pub executables: Vec<String>,
    pub file_count: usize,
}

impl ZipLayout {
    pub fn launch_paths(&self, strip: usize) -> Vec<String> {
        self.executables
            .iter()
            .filter_map(|path| stripped_path(path, strip))
            .collect()
    }

    pub fn contains_entrypoint(&self, entrypoint: &str, strip: usize) -> bool {
        let Ok(entrypoint) = validate_rel_path(entrypoint) else {
            return false;
        };
        self.launch_paths(strip).iter().any(|path| path == &entrypoint)
    }
}

pub fn stripped_path(path: &str, strip: usize) -> Option<String> {
    if strip > 8 {
        return None;
    }
    let normalized = validate_rel_path(path).ok()?;
    let parts: Vec<_> = normalized.split('/').collect();
    (parts.len() > strip).then(|| parts[strip..].join("/"))
}

pub fn inspect_zip_layout(path: &Path) -> Result<ZipLayout, CoreError> {
    let mut zip = zip::ZipArchive::new(File::open(path)?)
        .map_err(|error| CoreError::Archive(format!("无法读取 ZIP 文件目录：{error}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(CoreError::Archive("ZIP 条目超过 100000，停止读取预览。".into()));
    }
    let mut executables = Vec::new();
    let mut seen = BTreeSet::new();
    let mut file_count = 0;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|error| CoreError::Archive(format!("无法读取 ZIP 条目：{error}")))?;
        if entry.is_symlink() || entry.enclosed_name().is_none() {
            return Err(CoreError::Archive(
                "ZIP 包含链接或越界路径，不能作为安全安装预览。".into(),
            ));
        }
        let raw = entry.name();
        if raw.len() > 2048 || raw.chars().any(char::is_control) || raw.contains(':') {
            return Err(CoreError::Archive("ZIP 文件名过长或包含不安全字符。".into()));
        }
        let relative = validate_rel_path(raw)?;
        if entry.is_dir() {
            continue;
        }
        if !seen.insert(relative.to_lowercase()) {
            return Err(CoreError::Archive(format!(
                "ZIP 包含重名文件，不能确定安装结果：{relative}"
            )));
        }
        file_count += 1;
        if relative.to_ascii_lowercase().ends_with(".exe") {
            executables.push(relative);
            if executables.len() > MAX_EXECUTABLES {
                return Err(CoreError::Archive(
                    "ZIP 中 EXE 超过 256 个，请核对是否选择了正确的应用包。".into(),
                ));
            }
        }
    }
    executables.sort();
    Ok(ZipLayout {
        executables,
        file_count,
    })
}

/// Actionable errors use actual extracted names, never a guessed download filename.
pub fn missing_entrypoint_message(expected: &str, strip: usize, extracted: &[String]) -> String {
    let candidates: Vec<_> = extracted
        .iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(".exe"))
        .collect();
    let detail = if candidates.is_empty() {
        "当前解压结果没有 EXE；请检查解压层数或是否选择了源码/非 Windows 包。".to_owned()
    } else {
        let mut names: Vec<_> = candidates
            .iter()
            .take(8)
            .map(|name| name.chars().take(256).collect::<String>())
            .collect();
        names.sort();
        format!(
            "当前解压结果实际包含的 EXE：{}{}。",
            names.join("；"),
            if candidates.len() > 8 {
                format!("（共 {} 个，仅列前 8 个）", candidates.len())
            } else {
                String::new()
            }
        )
    };
    format!(
        "安装包解压后没有启动文件「{expected}」（去掉 {strip} 层目录）。{detail}\n启动路径必须填写包内主程序的相对路径，不是 ZIP 的下载文件名。GitHub 应用请到「发布中心 → GitHub Release → 编辑规则 / 核对资产 → 读取已下载 ZIP」选择主程序并保存，再重新打开安装确认。原安装未改动。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn make_zip(path: &Path, names: &[&str]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for name in names {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"not executed").unwrap();
        }
        zip.finish().unwrap();
    }
    #[test]
    fn download_filename_does_not_determine_real_executable() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("remote-mcp-client-windows-x86_64-pro.zip");
        make_zip(
            &path,
            &["RemoteMcpClient.exe", "config.json", "helpers/agent.exe"],
        );
        let layout = inspect_zip_layout(&path).unwrap();
        assert_eq!(layout.file_count, 3);
        assert!(layout.contains_entrypoint("RemoteMcpClient.exe", 0));
        assert!(!layout.contains_entrypoint("remote-mcp-client-windows-x86_64-pro.exe", 0));
        assert!(!temp.path().join("RemoteMcpClient.exe").exists());
    }
    #[test]
    fn nested_path_and_strip_are_explicit_not_guessed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("package.zip");
        make_zip(&path, &["bundle/bin/App.exe", "bundle/data/config.json"]);
        let layout = inspect_zip_layout(&path).unwrap();
        assert_eq!(layout.launch_paths(0), ["bundle/bin/App.exe"]);
        assert_eq!(layout.launch_paths(1), ["bin/App.exe"]);
        assert_eq!(layout.launch_paths(2), ["App.exe"]);
        assert!(layout.launch_paths(3).is_empty());
        assert!(!layout.contains_entrypoint("../App.exe", 0));
    }
    #[test]
    fn duplicate_or_traversing_archive_paths_are_not_suggested() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("package.zip");
        make_zip(&path, &["../App.exe"]);
        assert!(inspect_zip_layout(&path).is_err());
        make_zip(&path, &["App.exe", "app.exe"]);
        assert!(inspect_zip_layout(&path).is_err());
    }
    #[test]
    fn failure_lists_actual_paths_without_selecting_a_helper() {
        let message =
            missing_entrypoint_message("wrong.exe", 0, &["bin/Actual.exe".into(), "helper.exe".into()]);
        assert!(message.contains("bin/Actual.exe"));
        assert!(message.contains("helper.exe"));
        assert!(message.contains("原安装未改动"));
        assert!(missing_entrypoint_message("wrong.exe", 1, &[]).contains("没有 EXE"));
    }
}
