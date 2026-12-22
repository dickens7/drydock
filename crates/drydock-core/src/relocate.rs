use std::fs::{self, File};
use std::path::Path;

use drydock_manifest::{AppKind, LocalState};

use crate::error::CoreError;
use crate::paths::PathLayout;
use crate::state_store::save_state;

/// Copy-First safe directory relocation inspired by `storytold/craft-launcher`:
/// 1. Validates destination is empty/non-existent and not nested inside another managed app.
/// 2. Copies all files without following symlinks and flushes every copied file to disk.
/// 3. Atomically switches `state.json` to the new location.
/// 4. Retires the old folder by renaming it aside, then removes it if unlocked.
///
/// Stopping at any point leaves at least one complete, launchable copy on disk.
pub fn relocate_installed_app(
    app_id: &str,
    new_dir: &Path,
    state: &mut LocalState,
    layout: &PathLayout,
) -> Result<(), CoreError> {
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

    if new_dir.exists() {
        return Err(CoreError::InvalidInstallDir {
            target: new_dir.display().to_string(),
            reason: "destination folder already exists; choose a fresh directory".into(),
        });
    }

    let old_dir = layout.resolve_stored_path(&entry.install_dir);
    if !old_dir.is_dir() {
        return Err(CoreError::InvalidInstallDir {
            target: old_dir.display().to_string(),
            reason: "existing installation folder is missing".into(),
        });
    }

    // 1. Copy everything cleanly without following symlinks, syncing each file to disk.
    if let Err(err) = copy_and_sync_tree(&old_dir, new_dir) {
        let _ = fs::remove_dir_all(new_dir);
        return Err(err);
    }

    // 2. Atomically switch state.json so Drydock now points at `new_dir`.
    if let Some(mut_entry) = state.installed.get_mut(app_id) {
        mut_entry.install_dir = layout.to_stored_path(new_dir);
    }
    if let Err(err) = save_state(layout, state) {
        // Revert in-memory state and clean partial copy if state persistence failed.
        if let Some(mut_entry) = state.installed.get_mut(app_id) {
            mut_entry.install_dir = entry.install_dir;
        }
        let _ = fs::remove_dir_all(new_dir);
        return Err(err);
    }

    // 3. Retire the old folder as one unit so running copies are not partially shredded.
    let retired = old_dir.with_extension("retiring");
    if fs::rename(&old_dir, &retired).is_ok() {
        let _ = fs::remove_dir_all(&retired);
    }

    Ok(())
}

fn copy_and_sync_tree(src: &Path, dst: &Path) -> Result<(), CoreError> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Err(CoreError::InvalidInstallDir {
            target: src.display().to_string(),
            reason: "refusing to follow symlink during relocation".into(),
        });
    }
    if meta.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
        let f = File::open(dst)?;
        let _ = f.sync_all();
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_and_sync_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}
