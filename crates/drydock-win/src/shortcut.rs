use std::path::Path;

use crate::error::WinError;

/// Creates a Windows `.lnk` shortcut directly via COM `IShellLinkW` + `IPersistFile`.
/// Never invokes PowerShell, `wscript`, or any script interpreter.
#[cfg(windows)]
pub fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: Option<&Path>,
    args: &[String],
    description: &str,
) -> Result<(), WinError> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let wide_target = to_wide(target_exe.to_string_lossy().as_ref());
    let wide_lnk = to_wide(lnk_path.to_string_lossy().as_ref());
    let wide_desc = to_wide(description);
    let args_joined = args.join(" ");
    let wide_args = to_wide(&args_joined);
    let wide_workdir = working_dir.map(|d| to_wide(d.to_string_lossy().as_ref()));

    // SAFETY: Standard STA COM initialization, creation of ShellLink CLSID, and balanced cleanup.
    #[allow(unsafe_code)]
    unsafe {
        let init_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let did_init = init_hr.is_ok();

        let result: Result<(), windows::core::Error> = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(wide_target.as_ptr()))?;
            if !args_joined.is_empty() {
                link.SetArguments(PCWSTR(wide_args.as_ptr()))?;
            }
            if let Some(wd) = &wide_workdir {
                link.SetWorkingDirectory(PCWSTR(wd.as_ptr()))?;
            }
            if !description.is_empty() {
                link.SetDescription(PCWSTR(wide_desc.as_ptr()))?;
            }
            let persist: IPersistFile = link.cast()?;
            persist.Save(PCWSTR(wide_lnk.as_ptr()), true)?;
            Ok(())
        })();

        if did_init {
            CoUninitialize();
        }

        result.map_err(|e| WinError::Win32 {
            api: "IShellLinkW::Save",
            code: e.code().0 as u32,
            message: e.to_string(),
        })
    }
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(not(windows))]
pub fn create_shortcut(
    _lnk_path: &Path,
    _target_exe: &Path,
    _working_dir: Option<&Path>,
    _args: &[String],
    _description: &str,
) -> Result<(), WinError> {
    Ok(())
}
