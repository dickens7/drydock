use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::error::WinError;

fn backup_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Atomically replaces the currently running `drydock.exe` (and optionally sibling
/// `drydock-helper.exe`) by leveraging Windows' ability to rename a running executable,
/// spawns the newly installed binary with `--cleanup-old --wait-pid <pid>`, and rolls back
/// automatically on any failure.
pub fn apply_self_update<F>(
    new_launcher: &Path,
    new_helper: Option<&Path>,
    extra_relaunch_args: &[String],
    release_single_instance: F,
) -> Result<(), WinError>
where
    F: FnOnce(),
{
    let current_exe = std::env::current_exe()?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| WinError::SelfUpdate("cannot determine current executable directory".into()))?;
    let current_backup = backup_path_for(&current_exe);

    let helper_name = if cfg!(windows) {
        "drydock-helper.exe"
    } else {
        "drydock-helper"
    };
    let helper_target = exe_dir.join(helper_name);
    let helper_backup = backup_path_for(&helper_target);

    if current_backup.exists() {
        let _ = fs::remove_file(&current_backup);
    }
    if helper_backup.exists() {
        let _ = fs::remove_file(&helper_backup);
    }

    // 1. Release single-instance mutex so the newly spawned process will not immediately exit.
    release_single_instance();

    // 2. Move current exe aside.
    fs::rename(&current_exe, &current_backup).map_err(|e| {
        WinError::SelfUpdate(format!(
            "failed to rename running executable `{}` -> `{}`: {e}",
            current_exe.display(),
            current_backup.display()
        ))
    })?;

    // 3. Optionally swap sibling helper executable.
    let mut helper_swapped = false;
    if let Some(new_helper_path) = new_helper {
        if helper_target.exists()
            && let Err(e) = fs::rename(&helper_target, &helper_backup)
        {
            let _ = fs::rename(&current_backup, &current_exe);
            return Err(WinError::SelfUpdate(format!(
                "failed to back up helper `{}`: {e}",
                helper_target.display()
            )));
        }
        if let Err(e) = move_or_copy(new_helper_path, &helper_target) {
            if helper_backup.exists() {
                let _ = fs::rename(&helper_backup, &helper_target);
            }
            let _ = fs::rename(&current_backup, &current_exe);
            return Err(WinError::SelfUpdate(format!(
                "failed to place new helper `{}`: {e}",
                helper_target.display()
            )));
        }
        helper_swapped = true;
    }

    // 4. Move new launcher into place.
    if let Err(e) = move_or_copy(new_launcher, &current_exe) {
        rollback(
            &current_exe,
            &current_backup,
            helper_swapped.then_some((&helper_target, &helper_backup)),
        );
        return Err(WinError::SelfUpdate(format!(
            "failed to place new launcher `{}`: {e}",
            current_exe.display()
        )));
    }

    // 5. Spawn new launcher to take over and clean up `.old` backups once we exit.
    let pid = std::process::id().to_string();
    let mut cmd = Command::new(&current_exe);
    cmd.args(["--cleanup-old", "--wait-pid", &pid]);
    cmd.args(extra_relaunch_args);
    let spawn_res = cmd.spawn();

    if let Err(e) = spawn_res {
        let _ = fs::remove_file(&current_exe);
        rollback(
            &current_exe,
            &current_backup,
            helper_swapped.then_some((&helper_target, &helper_backup)),
        );
        return Err(WinError::SelfUpdate(format!(
            "failed to launch updated binary `{}`: {e}",
            current_exe.display()
        )));
    }

    Ok(())
}

fn move_or_copy(src: &Path, dst: &Path) -> std::io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(src, dst)?;
            let _ = fs::remove_file(src);
            Ok(())
        }
    }
}

fn rollback(current_exe: &Path, current_backup: &Path, helper: Option<(&Path, &Path)>) {
    if current_backup.exists() {
        let _ = fs::rename(current_backup, current_exe);
    }
    if let Some((helper_target, helper_backup)) = helper {
        let _ = fs::remove_file(helper_target);
        if helper_backup.exists() {
            let _ = fs::rename(helper_backup, helper_target);
        }
    }
}

/// Called on startup when `--cleanup-old` is passed: waits briefly for `wait_pid` to exit
/// and removes leftover `*.old` binaries next to the current executable.
pub fn cleanup_old_binaries(wait_pid: Option<u32>) {
    if let Some(pid) = wait_pid {
        wait_for_pid_exit(pid);
    }

    let Ok(current_exe) = std::env::current_exe() else {
        return;
    };
    let mut targets = vec![backup_path_for(&current_exe)];
    if let Some(dir) = current_exe.parent() {
        let helper_old = if cfg!(windows) {
            dir.join("drydock-helper.exe.old")
        } else {
            dir.join("drydock-helper.old")
        };
        targets.push(helper_old);
    }

    for target in targets {
        if !target.exists() {
            continue;
        }
        for _ in 0..10 {
            if fs::remove_file(&target).is_ok() || !target.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(windows)]
fn wait_for_pid_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    // SAFETY: `OpenProcess` with `PROCESS_SYNCHRONIZE` returns a handle we wait on briefly and close.
    #[allow(unsafe_code)]
    if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        #[allow(unsafe_code)]
        unsafe {
            let _ = WaitForSingleObject(handle, 10_000);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
fn wait_for_pid_exit(_pid: u32) {
    thread::sleep(Duration::from_millis(150));
}
