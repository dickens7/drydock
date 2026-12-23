use std::path::Path;
use std::process::Command;

use crate::error::WinError;

/// Hides a native Win32 window asynchronously via `ShowWindowAsync(SW_HIDE)`.
/// Using `ShowWindowAsync` avoids synchronously re-entering GPUI's `WndProc` while
/// `on_window_should_close` or action handlers hold a `RefCell` borrow on GPUI `App` state.
pub fn hide_window_hwnd(hwnd_raw: isize) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindowAsync};

        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            // SAFETY: Valid Win32 HWND obtained from GPUI's RawWindowHandle; `ShowWindowAsync`
            // posts to the window's message queue without synchronous re-entrancy.
            #[allow(unsafe_code)]
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_raw;
    }
}

/// Restores, shows, and brings a native Win32 window to the foreground asynchronously.
pub fn show_and_focus_hwnd(hwnd_raw: isize) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindowAsync,
        };

        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            // SAFETY: Valid Win32 HWND obtained from GPUI's RawWindowHandle.
            #[allow(unsafe_code)]
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindowAsync(hwnd, SW_SHOW);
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

/// Launches a local executable, `.lnk` shortcut, `.url` shortcut, or batch script.
/// Automatically falls back to `ShellExecuteW` on Windows when `CreateProcessW` returns
/// `ERROR_ELEVATION_REQUIRED` (os error 740) for UAC-manifested executables.
pub fn open_shell_target(path: &Path, args: &[String], working_dir: Option<&Path>) -> Result<(), WinError> {
    let is_shell_only = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));

    #[cfg(windows)]
    if is_shell_only {
        return shell_execute_open(path, args, working_dir);
    }

    let _ = is_shell_only;
    if path.is_dir() {
        return Err(WinError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("启动目标 `{}` 是文件夹而非可执行程序 (.exe)", path.display()),
        )));
    }
    if !path.exists() {
        return Err(WinError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("找不到可执行文件 `{}`", path.display()),
        )));
    }

    let mut cmd = Command::new(path);
    cmd.args(args);
    let effective_wd = working_dir
        .filter(|d| d.is_dir())
        .or_else(|| path.parent().filter(|d| d.is_dir()));
    if let Some(dir) = effective_wd {
        cmd.current_dir(dir);
    }

    match cmd.spawn() {
        Ok(_) => Ok(()),
        #[cfg(windows)]
        Err(err) if err.raw_os_error() == Some(740) => shell_execute_open(path, args, effective_wd),
        Err(err) => Err(WinError::Io(err)),
    }
}

#[cfg(windows)]
fn shell_execute_open(path: &Path, args: &[String], working_dir: Option<&Path>) -> Result<(), WinError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    let file_w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let params_str = join_windows_args(args);
    let params_w: Option<Vec<u16>> = if params_str.is_empty() {
        None
    } else {
        Some(params_str.encode_utf16().chain(Some(0)).collect())
    };
    let dir_w: Option<Vec<u16>> = working_dir.map(|d| d.as_os_str().encode_wide().chain(Some(0)).collect());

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
            message: format!("failed to open `{}`", path.display()),
        });
    }
    Ok(())
}

/// Properly quotes Windows command-line arguments containing spaces, tabs, or quotes.
pub fn join_windows_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_windows_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            out.push(ch);
            backslashes = 0;
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_args_with_spaces_and_trailing_backslashes() {
        let joined = join_windows_args(&[
            "-projectPath".to_owned(),
            r"D:\Unity Projects\My Game\".to_owned(),
            "-quit".to_owned(),
        ]);
        assert_eq!(joined, r#"-projectPath "D:\Unity Projects\My Game\\" -quit"#);
    }
}
