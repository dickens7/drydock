//! Prepare a complete replacement beside the installation before touching old files.
//! The sibling staging directory makes the commit same-volume, including custom drives.
use super::{CoreError, copy_recursively_no_symlinks, extract_archive};
use drydock_manifest::{ArtifactFormat, PortableManifest, validate_rel_path};
use std::{fs, path::Path};

fn plain_directory_tree(path: &Path) -> Result<(), CoreError> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = meta.file_type().is_symlink();
    if linked {
        return Err(CoreError::InstallFailed(format!(
            "安装目录包含链接或重解析点，已停止替换：{}",
            path.display()
        )));
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            plain_directory_tree(&entry?.path())?;
        }
    }
    Ok(())
}

pub(super) fn install_archive(
    manifest: &PortableManifest,
    archive: &Path,
    format: ArtifactFormat,
    strip: usize,
    target: &Path,
) -> Result<(), CoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| CoreError::InstallFailed("安装目录没有父目录".into()))?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".drydock-stage-")
        .tempdir_in(parent)?;
    let extracted = extract_archive(archive, format, stage.path(), strip)?;
    let entrypoint = validate_rel_path(&manifest.entrypoint)?;
    if !stage.path().join(&entrypoint).is_file() {
        return Err(CoreError::InstallFailed(
            crate::archive_layout::missing_entrypoint_message(&entrypoint, strip, &extracted),
        ));
    }
    // Reject junctions as well as symbolic links before preserving any user data.
    if target.exists() {
        plain_directory_tree(target)?;
    }
    for keep in &manifest.keep_paths {
        let relative = validate_rel_path(keep)?;
        let old = target.join(&relative);
        if !old.exists() {
            continue;
        }
        let new = stage.path().join(&relative);
        if new.is_dir() {
            fs::remove_dir_all(&new)?;
        } else if new.is_file() {
            fs::remove_file(&new)?;
        }
        if let Some(parent) = new.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_recursively_no_symlinks(&old, &new)?;
    }
    if !stage.path().join(entrypoint).is_file() {
        return Err(CoreError::InstallFailed(
            "保留路径覆盖了启动文件，请修正应用清单。原安装未改动。".into(),
        ));
    }
    // Catch the common running-program case before moving any directory.
    if target.join(&manifest.entrypoint).is_file() {
        fs::OpenOptions::new()
            .write(true)
            .open(target.join(&manifest.entrypoint))
            .map_err(|error| CoreError::AppFileLocked {
                app_id: manifest.id.clone(),
                path: format!("{} ({error})", target.display()),
            })?;
    }
    commit_replacement(stage.path(), target, |from, to| fs::rename(from, to))
}

fn commit_replacement(
    staged: &Path,
    target: &Path,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), CoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| CoreError::InstallFailed("安装目录没有父目录".into()))?;
    // Keep the recovery folder across panics/process interruption. Only remove it
    // after a successful commit or a confirmed rollback; never delete arbitrary backups.
    let recovery = tempfile::Builder::new()
        .prefix(".drydock-recovery-")
        .tempdir_in(parent)?
        .keep();
    let previous = recovery.join("previous");
    let had_previous = target.exists();
    if had_previous && let Err(error) = rename(target, &previous) {
        let _ = fs::remove_dir(&recovery);
        return Err(CoreError::InstallFailed(format!(
            "无法替换安装目录，请先关闭应用和占用该目录的程序。原安装未改动：{} ({error})",
            target.display()
        )));
    }
    if let Err(error) = rename(staged, target) {
        if had_previous && let Err(restore) = fs::rename(&previous, target) {
            tracing::error!(target = %target.display(), backup = %previous.display(), %error, %restore, "installation rollback requires recovery");
            return Err(CoreError::InstallFailed(format!(
                "写入安装目录失败：{error}；恢复失败：{restore}。旧文件完整保留在 {}，请勿删除。",
                previous.display()
            )));
        }
        let _ = fs::remove_dir(&recovery);
        return Err(CoreError::InstallFailed(format!(
            "替换失败，原安装已恢复：{error}"
        )));
    }
    if let Err(error) = fs::remove_dir_all(&recovery) {
        tracing::warn!(backup = %recovery.display(), %error, "installed successfully; old files retained for cleanup");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_commit_restores_the_complete_previous_directory() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("app");
        let stage = root.path().join("stage");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(target.join("old.exe"), b"old binary").unwrap();
        fs::write(target.join("config.json"), b"user settings").unwrap();
        fs::write(stage.join("new.exe"), b"new binary").unwrap();
        let mut calls = 0;
        assert!(
            commit_replacement(&stage, &target, |from, to| {
                calls += 1;
                if calls == 2 {
                    Err(std::io::Error::other("simulated commit failure"))
                } else {
                    fs::rename(from, to)
                }
            })
            .is_err()
        );
        assert_eq!(fs::read(target.join("old.exe")).unwrap(), b"old binary");
        assert_eq!(fs::read(target.join("config.json")).unwrap(), b"user settings");
        assert!(!target.join("new.exe").exists());
    }
    #[test]
    fn locked_destination_is_untouched() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("app");
        let stage = root.path().join("stage");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(target.join("old.exe"), b"old binary").unwrap();
        assert!(
            commit_replacement(&stage, &target, |_, _| Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "locked"
            )))
            .is_err()
        );
        assert_eq!(fs::read(target.join("old.exe")).unwrap(), b"old binary");
    }
}

#[cfg(test)]
mod archive_regressions {
    use super::*;
    use std::io::Write;
    fn manifest() -> PortableManifest {
        serde_json::from_value(serde_json::json!({
            "schema_version":1,"id":"fixture-tool","name":"Fixture","default_subdir":"fixture",
            "entrypoint":"bin/app.exe","keep_paths":["settings.json"],"releases":[]
        }))
        .unwrap()
    }
    fn zip(path: &Path, entrypoint: bool) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(
            if entrypoint {
                "bin/app.exe"
            } else {
                "unexpected/app.exe"
            },
            options,
        )
        .unwrap();
        zip.write_all(b"new binary").unwrap();
        zip.start_file("settings.json", options).unwrap();
        zip.write_all(b"factory config").unwrap();
        zip.finish().unwrap();
    }
    #[test]
    fn wrong_archive_entrypoint_leaves_old_program_and_settings_intact() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("app");
        fs::create_dir_all(target.join("bin")).unwrap();
        fs::write(target.join("bin/app.exe"), b"old binary").unwrap();
        fs::write(target.join("settings.json"), b"user config").unwrap();
        let archive = root.path().join("package.zip");
        zip(&archive, false);
        let error = install_archive(&manifest(), &archive, ArtifactFormat::Zip, 0, &target).unwrap_err();
        assert!(error.to_string().contains("没有启动文件"));
        assert!(error.to_string().contains("unexpected/app.exe"));
        assert_eq!(fs::read(target.join("bin/app.exe")).unwrap(), b"old binary");
        assert_eq!(fs::read(target.join("settings.json")).unwrap(), b"user config");
    }
    #[test]
    fn reinstall_swaps_binary_and_preserves_selected_configuration() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("app");
        fs::create_dir_all(target.join("bin")).unwrap();
        fs::write(target.join("bin/app.exe"), b"old binary").unwrap();
        fs::write(target.join("settings.json"), b"user config").unwrap();
        let archive = root.path().join("package.zip");
        zip(&archive, true);
        install_archive(&manifest(), &archive, ArtifactFormat::Zip, 0, &target).unwrap();
        assert_eq!(fs::read(target.join("bin/app.exe")).unwrap(), b"new binary");
        assert_eq!(fs::read(target.join("settings.json")).unwrap(), b"user config");
    }
}
