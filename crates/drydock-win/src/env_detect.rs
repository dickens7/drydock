use std::path::{Path, PathBuf};
use std::process::Command;

/// Expands `%VAR%` environment placeholders on Windows (and `$VAR` / `%VAR%` safely).
pub fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%'
            && let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == '%')
        {
            let key: String = chars[i + 1..i + 1 + end_rel].iter().collect();
            if !key.is_empty()
                && let Ok(val) = std::env::var(&key)
            {
                out.push_str(&val);
                i += end_rel + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Checks whether a file exists after expanding environment variables.
pub fn detect_file_exists(raw_path: &str) -> bool {
    let expanded = expand_env_vars(raw_path);
    Path::new(&expanded).exists()
}

/// Checks whether a Unity license file is present on the machine.
pub fn detect_unity_license() -> Option<PathBuf> {
    let program_data = std::env::var("PROGRAMDATA").ok()?;
    let candidates = [
        PathBuf::from(&program_data).join("Unity").join("Unity_lic.ulf"),
        PathBuf::from(&program_data)
            .join("Unity")
            .join("config")
            .join("services-config.json"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Detects Visual Studio / Build Tools components by invoking `vswhere.exe` directly
/// (no PowerShell or cmd).
pub fn detect_vswhere(requires_component: &str, min_version: Option<&str>) -> bool {
    let Ok(pf86) = std::env::var("ProgramFiles(x86)") else {
        return false;
    };
    let vswhere = PathBuf::from(pf86)
        .join("Microsoft Visual Studio")
        .join("Installer")
        .join("vswhere.exe");
    if !vswhere.is_file() {
        return false;
    }

    let mut cmd = Command::new(vswhere);
    cmd.args([
        "-latest",
        "-products",
        "*",
        "-requires",
        requires_component,
        "-property",
        "installationPath",
    ]);
    if let Some(ver) = min_version {
        cmd.args(["-version", ver]);
    }
    match cmd.output() {
        Ok(out) => out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        Err(_) => false,
    }
}

/// Checks whether a Windows Registry key (and optional value name) exists using pure Win32 APIs.
#[cfg(windows)]
pub fn detect_registry(hive: &str, subkey: &str, value_name: Option<&str>) -> bool {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    let root = match hive.to_ascii_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKCU" | "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        _ => return false,
    };

    let wide_subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = HKEY::default();

    // SAFETY: `wide_subkey` is NUL-terminated; `handle` is closed before returning.
    #[allow(unsafe_code)]
    let open_res = unsafe { RegOpenKeyExW(root, PCWSTR(wide_subkey.as_ptr()), 0, KEY_READ, &mut handle) };
    if open_res.is_err() {
        return false;
    }

    let found = if let Some(val) = value_name {
        let wide_val: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: querying existence of value on open key `handle`.
        #[allow(unsafe_code)]
        unsafe {
            RegQueryValueExW(handle, PCWSTR(wide_val.as_ptr()), None, None, None, None).is_ok()
        }
    } else {
        true
    };

    // SAFETY: closing our opened registry key handle.
    #[allow(unsafe_code)]
    let _ = unsafe { RegCloseKey(handle) };
    found
}

#[cfg(not(windows))]
pub fn detect_registry(_hive: &str, _subkey: &str, _value_name: Option<&str>) -> bool {
    false
}

/// Runs a direct executable detection check (no shell interpolation).
pub fn detect_command(program: &str, args: &[String]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}
