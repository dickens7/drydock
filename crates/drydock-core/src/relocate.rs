use std::fs::{self, Metadata, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};

use drydock_manifest::{AppKind, InstalledEntry, LocalState, StoredPath};

use crate::error::CoreError;
use crate::paths::PathLayout;
use crate::state_store::save_state;

/// Copy-first directory relocation inspired by `storytold/craft-launcher`:
/// 1. Validates the fresh destination has no overlap with existing managed directories.
/// 2. Exclusively creates the destination, copies files, and flushes each writable handle.
/// 3. Atomically switches `state.json` to the new location.
/// 4. Retires the old folder by renaming it aside, then removes it if unlocked.
pub fn relocate_installed_app(
    app_id: &str,
    new_dir: &Path,
    state: &mut LocalState,
    layout: &PathLayout,
) -> Result<(), CoreError> {
    let mut prepared = PreparedRelocation::prepare(app_id, new_dir, state, layout)?;
    prepared.commit(state, layout)?;
    prepared.retire_source();
    Ok(())
}

pub(crate) struct PreparedRelocation {
    app_id: String,
    original_entry: InstalledEntry,
    old_dir: PathBuf,
    destination: PathBuf,
    stored_destination: StoredPath,
    committed: bool,
}

impl PreparedRelocation {
    /// Copies into an exclusively owned directory without mutating application state.
    pub(crate) fn prepare(
        app_id: &str,
        new_dir: &Path,
        state: &LocalState,
        layout: &PathLayout,
    ) -> Result<Self, CoreError> {
        let entry = state
            .installed
            .get(app_id)
            .ok_or_else(|| CoreError::NotInstalled(app_id.to_owned()))?
            .clone();
        if entry.kind == AppKind::Installer {
            return Err(CoreError::InvalidInstallDir {
                target: new_dir.display().to_string(),
                reason: "system-managed installer packages cannot be copy-relocated".into(),
            });
        }
        layout.validate_install_target(app_id, new_dir, state)?;
        let old_dir = resolved_path(&layout.resolve_stored_path(&entry.install_dir))?;
        let destination = resolved_path(new_dir)?;
        let old_comparison = comparison_path(&old_dir);
        let destination_comparison = comparison_path(&destination);
        if old_comparison.starts_with(&destination_comparison)
            || destination_comparison.starts_with(&old_comparison)
        {
            return Err(CoreError::InvalidInstallDir {
                target: new_dir.display().to_string(),
                reason: "source and destination directories must not overlap".into(),
            });
        }
        validate_relocation_target(app_id, &destination, state, layout)?;
        if !old_dir.is_dir() {
            return Err(CoreError::InvalidInstallDir {
                target: old_dir.display().to_string(),
                reason: "existing installation folder is missing".into(),
            });
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| CoreError::io_path("创建迁移目标父目录", parent, error))?;
        }
        // Recheck ancestors after creating any missing parent directories.
        resolved_path(&destination)?;
        fs::create_dir(&destination)
            .map_err(|error| CoreError::io_path("创建独立迁移目录", &destination, error))?;
        let mut prepared = Self {
            app_id: app_id.to_owned(),
            original_entry: entry,
            old_dir,
            destination,
            stored_destination: layout.to_stored_path(new_dir),
            committed: false,
        };
        copy_and_sync_children(&prepared.old_dir, &prepared.destination)?;
        // Recheck the copied tree while no state lock is held.
        prepared.destination = resolved_path(&prepared.destination)?;
        Ok(prepared)
    }

    /// Merges the new path into the latest state after revalidating concurrent changes.
    pub(crate) fn commit(&mut self, state: &mut LocalState, layout: &PathLayout) -> Result<(), CoreError> {
        if state.installed.get(&self.app_id) != Some(&self.original_entry) {
            return Err(CoreError::InstallFailed(
                "应用安装状态在迁移期间发生变化，请重试".into(),
            ));
        }
        // Recheck both names as in prepare. The path saved to state can still use
        // a Windows 8.3 alias even though canonicalization expanded the copy target.
        let stored_path = layout.resolve_stored_path(&self.stored_destination);
        layout.validate_install_target(&self.app_id, &stored_path, state)?;
        validate_relocation_target(&self.app_id, &self.destination, state, layout)?;
        if let Some(entry) = state.installed.get_mut(&self.app_id) {
            entry.install_dir = self.stored_destination.clone();
        }
        if let Err(error) = save_state(layout, state) {
            if let Some(entry) = state.installed.get_mut(&self.app_id) {
                entry.install_dir = self.original_entry.install_dir.clone();
            }
            return Err(error);
        }
        self.committed = true;
        Ok(())
    }

    /// Retires the old folder after the state lock has been released.
    pub(crate) fn retire_source(self) {
        if self.committed
            && let Some(parent) = self.old_dir.parent()
            && let Ok(retired) = tempfile::Builder::new()
                .prefix(".drydock-retiring-")
                .tempdir_in(parent)
        {
            // A private container gives rename a fresh child and owns its eventual cleanup.
            let _ = fs::rename(&self.old_dir, retired.path().join("app"));
        }
    }
}

impl Drop for PreparedRelocation {
    fn drop(&mut self) {
        if !self.committed {
            // Only the exclusively created destination belongs to this operation.
            let _ = fs::remove_dir_all(&self.destination);
        }
    }
}

fn validate_relocation_target(
    app_id: &str,
    destination: &Path,
    state: &LocalState,
    layout: &PathLayout,
) -> Result<(), CoreError> {
    let target = comparison_path(destination);
    layout.validate_install_target(app_id, &target, state)?;
    for (other_id, entry) in &state.installed {
        if other_id == app_id {
            continue;
        }
        let other_dir = layout.resolve_stored_path(&entry.install_dir);
        if layout.is_protected_dir(&other_dir).is_some() {
            continue;
        }
        let other = comparison_path(&other_dir);
        if target.starts_with(&other) || other.starts_with(&target) {
            return Err(CoreError::InvalidInstallDir {
                target: destination.display().to_string(),
                reason: format!("迁移目标与已管理应用 {other_id} 的目录冲突"),
            });
        }
    }
    Ok(())
}

fn reject_reparse_point(path: &Path, metadata: &Metadata) -> Result<(), CoreError> {
    #[cfg(windows)]
    let is_link = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let is_link = metadata.file_type().is_symlink();
    if is_link {
        return Err(CoreError::InvalidInstallDir {
            target: path.display().to_string(),
            reason: "relocation does not support symbolic links or reparse points".into(),
        });
    }
    Ok(())
}

fn resolved_path(path: &Path) -> Result<PathBuf, CoreError> {
    let absolute =
        std::path::absolute(path).map_err(|error| CoreError::io_path("解析迁移路径", path, error))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            value => normalized.push(value.as_os_str()),
        }
    }
    let mut existing_ancestor = None;
    for ancestor in normalized.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                reject_reparse_point(ancestor, &metadata)?;
                existing_ancestor.get_or_insert(ancestor);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(CoreError::io_path("读取迁移路径", ancestor, error)),
        }
    }
    let ancestor = existing_ancestor.ok_or_else(|| CoreError::InvalidInstallDir {
        target: path.display().to_string(),
        reason: "cannot resolve an existing parent directory".into(),
    })?;
    let resolved = ancestor
        .canonicalize()
        .map_err(|error| CoreError::io_path("解析迁移目录", ancestor, error))?;
    let suffix = normalized
        .strip_prefix(ancestor)
        .map_err(|error| CoreError::InstallFailed(format!("无法解析迁移路径：{error}")))?;
    Ok(resolved.join(suffix))
}

fn comparison_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    if cfg!(windows) {
        let path = normalized.to_string_lossy().to_lowercase();
        if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(&path))
        }
    } else {
        normalized
    }
}

fn copy_and_sync_children(src: &Path, dst: &Path) -> Result<(), CoreError> {
    let metadata =
        fs::symlink_metadata(src).map_err(|error| CoreError::io_path("读取迁移源目录", src, error))?;
    reject_reparse_point(src, &metadata)?;
    for entry in fs::read_dir(src).map_err(|error| CoreError::io_path("读取迁移源目录", src, error))? {
        let entry = entry?;
        let source = entry.path();
        let target = dst.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source)
            .map_err(|error| CoreError::io_path("读取迁移文件", &source, error))?;
        reject_reparse_point(&source, &metadata)?;
        if metadata.is_dir() {
            fs::create_dir(&target).map_err(|error| CoreError::io_path("创建迁移子目录", &target, error))?;
            copy_and_sync_children(&source, &target)?;
        } else if metadata.is_file() {
            copy_and_sync_file(&source, &target)?;
        } else {
            return Err(CoreError::InvalidInstallDir {
                target: source.display().to_string(),
                reason: "relocation supports regular files and directories only".into(),
            });
        }
    }
    Ok(())
}

fn copy_and_sync_file(src: &Path, dst: &Path) -> Result<(), CoreError> {
    let mut source_options = OpenOptions::new();
    source_options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        source_options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut source = source_options
        .open(src)
        .map_err(|error| CoreError::io_path("打开迁移源文件", src, error))?;
    let metadata = source
        .metadata()
        .map_err(|error| CoreError::io_path("读取迁移文件信息", src, error))?;
    reject_reparse_point(src, &metadata)?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|error| CoreError::io_path("创建迁移目标文件", dst, error))?;
    io::copy(&mut source, &mut target).map_err(|error| CoreError::io_path("复制迁移文件", dst, error))?;
    target
        .set_permissions(metadata.permissions())
        .map_err(|error| CoreError::io_path("设置迁移文件权限", dst, error))?;
    target
        .sync_all()
        .map_err(|error| CoreError::io_path("刷新迁移文件落盘", dst, error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use drydock_manifest::InstalledEntry;
    use tempfile::TempDir;

    use crate::state_store::load_state;

    fn installation(root: &Path) -> (PathLayout, LocalState, PathBuf) {
        let layout = PathLayout::portable(root.to_owned());
        layout.ensure_dirs().unwrap();
        let source = root.join("apps/example");
        fs::create_dir_all(source.join("config")).unwrap();
        fs::write(source.join("app.exe"), b"application").unwrap();
        fs::write(source.join("config/settings.ini"), b"theme=dark").unwrap();
        let mut state = LocalState::default();
        state.installed.insert(
            "example".into(),
            InstalledEntry {
                kind: AppKind::Portable,
                version: "1.0.0".into(),
                install_dir: layout.to_stored_path(&source),
                entrypoint_rel: Some("app.exe".into()),
                installed_at: Utc::now(),
                source_id: None,
                modules: Default::default(),
            },
        );
        save_state(&layout, &state).unwrap();
        (layout, state, source)
    }

    #[test]
    fn rejects_nested_destination_without_changing_source_or_state() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let original_state = state.clone();
        let target = source.join("config/../moved");

        assert!(relocate_installed_app("example", &target, &mut state, &layout).is_err());

        assert!(!source.join("moved").exists());
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, original_state);
        assert_eq!(load_state(&layout).unwrap(), original_state);
    }

    #[test]
    fn relocates_files_and_state_without_touching_existing_retirement_path() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let target = root.path().join("moved/example");
        let existing_retired = source.with_extension("retiring");
        fs::create_dir(&existing_retired).unwrap();
        fs::write(existing_retired.join("keep.txt"), b"keep").unwrap();

        relocate_installed_app("example", &target, &mut state, &layout).unwrap();

        assert_eq!(fs::read(target.join("app.exe")).unwrap(), b"application");
        assert_eq!(
            fs::read(target.join("config/settings.ini")).unwrap(),
            b"theme=dark"
        );
        assert!(!source.exists());
        assert_eq!(fs::read(existing_retired.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(
            state.installed["example"].install_dir,
            layout.to_stored_path(&target)
        );
        assert_eq!(load_state(&layout).unwrap(), state);
    }

    #[test]
    fn preserves_preexisting_destination_and_state() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let original_state = state.clone();
        let target = root.path().join("existing");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep").unwrap();

        assert!(relocate_installed_app("example", &target, &mut state, &layout).is_err());

        assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, original_state);
    }

    #[test]
    fn rolls_back_destination_and_memory_when_state_write_fails() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let original_state = state.clone();
        let target = root.path().join("moved");
        fs::create_dir(layout.state_file().with_extension("tmp")).unwrap();

        assert!(relocate_installed_app("example", &target, &mut state, &layout).is_err());

        assert!(!target.exists());
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, original_state);
        assert_eq!(load_state(&layout).unwrap(), original_state);
    }

    #[test]
    fn commit_preserves_other_installations_added_during_copy() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, _) = installation(root.path());
        let target = root.path().join("moved");
        let mut prepared = PreparedRelocation::prepare("example", &target, &state, &layout).unwrap();
        let mut other_entry = state.installed["example"].clone();
        other_entry.install_dir = layout.to_stored_path(&root.path().join("apps/other"));
        state.installed.insert("other".into(), other_entry.clone());

        prepared.commit(&mut state, &layout).unwrap();
        prepared.retire_source();

        assert_eq!(state.installed["other"], other_entry);
        assert_eq!(load_state(&layout).unwrap(), state);
    }

    #[test]
    fn commit_rejects_new_conflict_and_cleans_only_prepared_destination() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let target = root.path().join("moved");
        let mut prepared = PreparedRelocation::prepare("example", &target, &state, &layout).unwrap();
        let mut other_entry = state.installed["example"].clone();
        other_entry.install_dir = layout.to_stored_path(&target);
        state.installed.insert("other".into(), other_entry);
        save_state(&layout, &state).unwrap();
        let state_before_commit = state.clone();

        assert!(prepared.commit(&mut state, &layout).is_err());
        drop(prepared);

        assert!(!target.exists());
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, state_before_commit);
        assert_eq!(load_state(&layout).unwrap(), state_before_commit);
    }

    #[test]
    fn commit_rejects_new_child_of_stored_destination() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let target = root.path().join("moved");
        let mut prepared = PreparedRelocation::prepare("example", &target, &state, &layout).unwrap();
        let mut other = state.installed["example"].clone();
        other.install_dir = layout.to_stored_path(&target.join("child"));
        state.installed.insert("other".into(), other);
        save_state(&layout, &state).unwrap();
        let before = state.clone();

        assert!(matches!(
            prepared.commit(&mut state, &layout),
            Err(CoreError::InvalidInstallDir { .. })
        ));
        drop(prepared);

        assert!(!target.exists());
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, before);
        assert_eq!(load_state(&layout).unwrap(), before);
    }

    #[test]
    fn commit_rejects_changed_source_installation() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let target = root.path().join("moved");
        let mut prepared = PreparedRelocation::prepare("example", &target, &state, &layout).unwrap();
        state.installed.get_mut("example").unwrap().version = "2.0.0".into();
        let state_before_commit = state.clone();

        assert!(prepared.commit(&mut state, &layout).is_err());
        drop(prepared);

        assert!(!target.exists());
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, state_before_commit);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junction_without_copying_or_changing_external_files() {
        let root = TempDir::new().unwrap();
        let (layout, mut state, source) = installation(root.path());
        let original_state = state.clone();
        let external = root.path().join("external");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("keep.txt"), b"keep").unwrap();
        let junction = source.join("linked");
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(junction.to_string_lossy().replace('/', "\\"))
            .arg(external.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "junction creation failed: {output:?}");
        let target = root.path().join("moved");

        assert!(relocate_installed_app("example", &target, &mut state, &layout).is_err());

        assert!(!target.exists());
        assert_eq!(fs::read(external.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(fs::read(source.join("app.exe")).unwrap(), b"application");
        assert_eq!(state, original_state);
        assert_eq!(load_state(&layout).unwrap(), original_state);
        fs::remove_dir(junction).unwrap();
    }
}
