use std::path::Path;

use crate::error::WinError;

/// Hides a native Win32 window (used for minimize/close-to-tray and hiding the Quick Launcher).
pub fn hide_window_hwnd(hwnd_raw: isize) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};

        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            // SAFETY: Valid Win32 HWND obtained from GPUI's RawWindowHandle.
            #[allow(unsafe_code)]
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_raw;
    }
}

/// Restores, shows, and brings a native Win32 window to the foreground.
pub fn show_and_focus_hwnd(hwnd_raw: isize) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
        };

        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            // SAFETY: Valid Win32 HWND obtained from GPUI's RawWindowHandle.
            #[allow(unsafe_code)]
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_raw;
    }
}

/// Launches a local executable or Windows `.lnk` shortcut directly via Win32 `ShellExecuteW`
/// (for `.lnk`) or `std::process::Command` (for regular executables).
pub fn open_shell_target(path: &Path, args: &[String], working_dir: Option<&Path>) -> Result<(), WinError> {
    let is_lnk = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));

    #[cfg(windows)]
    if is_lnk {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};

        let file_w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let params_str = args.join(" ");
        let params_w: Option<Vec<u16>> = if params_str.is_empty() {
            None
        } else {
            Some(params_str.encode_utf16().chain(Some(0)).collect())
        };
        let dir_w: Option<Vec<u16>> =
            working_dir.map(|d| d.as_os_str().encode_wide().chain(Some(0)).collect());

        // SAFETY: All wide string buffers remain alive for the duration of `ShellExecuteW`.
        #[allow(unsafe_code)]
        let ret = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(file_w.as_ptr()),
                params_w.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
                dir_w.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
                SW_SHOWNORMAL,
            )
        };
        if (ret.0 as isize) <= 32 {
            return Err(WinError::Win32 {
                api: "ShellExecuteW",
                code: ret.0 as u32,
                message: format!("failed to open shortcut `{}`", path.display()),
            });
        }
        return Ok(());
    }

    let _ = is_lnk;
    let mut cmd = std::process::Command::new(path);
    cmd.args(args);
    if let Some(dir) = working_dir {
        cmd.current_dir(dir);
    } else if let Some(parent) = path.parent() {
        cmd.current_dir(parent);
    }
    cmd.spawn()?;
    Ok(())
}
