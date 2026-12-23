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

/// Discovers installed Unity Editor directories registered in Windows Registry under
/// `SOFTWARE\Unity Technologies\Installer\*` (HKLM 64-bit, HKLM WOW6432Node, and HKCU).
/// Returns `(subkey_name, install_dir)` pairs such as `("Unity 6000.7.1f1", "E:\\Program Files\\Unity 6000.7.1f1")`.
#[cfg(windows)]
pub fn discover_registry_unity_editor_dirs() -> Vec<(String, PathBuf)> {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    };

    let mut out = Vec::new();
    let installer_key = r"SOFTWARE\Unity Technologies\Installer";
    collect_unity_installers_from_hive(
        HKEY_LOCAL_MACHINE,
        installer_key,
        KEY_READ | KEY_WOW64_64KEY,
        &mut out,
    );
    collect_unity_installers_from_hive(
        HKEY_LOCAL_MACHINE,
        installer_key,
        KEY_READ | KEY_WOW64_32KEY,
        &mut out,
    );
    collect_unity_installers_from_hive(
        HKEY_CURRENT_USER,
        r"Software\Unity Technologies\Installer",
        KEY_READ,
        &mut out,
    );
    out
}

#[cfg(not(windows))]
pub fn discover_registry_unity_editor_dirs() -> Vec<(String, PathBuf)> {
    Vec::new()
}

#[cfg(windows)]
fn collect_unity_installers_from_hive(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
    out: &mut Vec<(String, PathBuf)>,
) {
    use windows::Win32::System::Registry::{HKEY, RegCloseKey, RegOpenKeyExW};
    use windows::core::PCWSTR;

    let wide_subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut parent = HKEY::default();
    // SAFETY: `wide_subkey` is NUL-terminated; `parent` is closed before returning.
    #[allow(unsafe_code)]
    let open_res = unsafe { RegOpenKeyExW(root, PCWSTR(wide_subkey.as_ptr()), 0, sam, &mut parent) };
    if open_res.is_err() {
        return;
    }

    for idx in 0..512u32 {
        let Some(child_name) = enum_subkey_name(parent, idx) else {
            break;
        };
        if let Some(dir) = read_unity_installer_dir(parent, &child_name, sam) {
            out.push((child_name, dir));
        }
    }

    // SAFETY: closing opened `parent` handle.
    #[allow(unsafe_code)]
    let _ = unsafe { RegCloseKey(parent) };
}

#[cfg(windows)]
fn enum_subkey_name(parent: windows::Win32::System::Registry::HKEY, idx: u32) -> Option<String> {
    use windows::Win32::System::Registry::RegEnumKeyExW;
    use windows::core::PWSTR;

    let mut name_buf = [0u16; 256];
    let mut name_len = name_buf.len() as u32;
    // SAFETY: `name_buf` holds `name_len` UTF-16 code units.
    #[allow(unsafe_code)]
    let res = unsafe {
        RegEnumKeyExW(
            parent,
            idx,
            PWSTR(name_buf.as_mut_ptr()),
            &mut name_len,
            None,
            PWSTR::null(),
            None,
            None,
        )
    };
    if res.is_err() {
        return None;
    }
    let slice = name_buf.get(..name_len as usize)?;
    Some(String::from_utf16_lossy(slice))
}

#[cfg(windows)]
fn read_unity_installer_dir(
    parent: windows::Win32::System::Registry::HKEY,
    child_name: &str,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY, RegCloseKey, RegOpenKeyExW};
    use windows::core::PCWSTR;

    let wide_child: Vec<u16> = child_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut child = HKEY::default();
    // SAFETY: `wide_child` is NUL-terminated; `child` is closed before returning.
    #[allow(unsafe_code)]
    let open_res = unsafe { RegOpenKeyExW(parent, PCWSTR(wide_child.as_ptr()), 0, sam, &mut child) };
    if open_res.is_err() {
        return None;
    }

    let loc = query_reg_sz(child, "Location x64").or_else(|| query_reg_sz(child, "Location"));

    // SAFETY: closing opened `child` handle.
    #[allow(unsafe_code)]
    let _ = unsafe { RegCloseKey(child) };

    loc.map(PathBuf::from)
}

#[cfg(windows)]
fn query_reg_sz(key: windows::Win32::System::Registry::HKEY, value_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegQueryValueExW};
    use windows::core::PCWSTR;

    let wide_name: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut val_type = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;
    // SAFETY: Querying required byte size for `wide_name`.
    #[allow(unsafe_code)]
    let size_res = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        )
    };
    if size_res.is_err() || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) || byte_len < 2 {
        return None;
    }

    let u16_len = (byte_len as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    let mut actual_bytes = (u16_len * 2) as u32;
    // SAFETY: `buf` provides `actual_bytes` writable bytes.
    #[allow(unsafe_code)]
    let read_res = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut actual_bytes),
        )
    };
    if read_res.is_err() {
        return None;
    }

    let slice = buf.get(..(actual_bytes as usize) / 2)?;
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Reads recently opened Unity project directories stored by Unity Editor under
/// `HKCU\Software\Unity Technologies\Unity Editor 5.x` (`RecentlyUsedProjectPaths-*`).
#[cfg(windows)]
pub fn discover_registry_recent_unity_projects() -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW};
    use windows::core::PCWSTR;

    let subkey = r"Software\Unity Technologies\Unity Editor 5.x";
    let wide_subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = HKEY::default();
    // SAFETY: `wide_subkey` is NUL-terminated; `handle` is closed before returning.
    #[allow(unsafe_code)]
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_subkey.as_ptr()),
            0,
            KEY_READ,
            &mut handle,
        )
    };
    if open_res.is_err() {
        return Vec::new();
    }

    let mut paths = Vec::new();
    for idx in 0..65_536u32 {
        let Some(val_name) = enum_value_name(handle, idx) else {
            break;
        };
        if val_name
            .to_ascii_lowercase()
            .starts_with("recentlyusedprojectpaths-")
            && let Some(p) = query_recent_project_value(handle, &val_name)
        {
            paths.push(p);
        }
    }

    // SAFETY: closing opened `handle`.
    #[allow(unsafe_code)]
    let _ = unsafe { RegCloseKey(handle) };
    paths
}

#[cfg(not(windows))]
pub fn discover_registry_recent_unity_projects() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(windows)]
fn enum_value_name(key: windows::Win32::System::Registry::HKEY, idx: u32) -> Option<String> {
    use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
    use windows::Win32::System::Registry::RegEnumValueW;
    use windows::core::PWSTR;

    let mut name_buf = vec![0u16; 16_384];
    let mut name_len = name_buf.len() as u32;
    // SAFETY: `name_buf` holds Win32 max value-name length (16,383 + NUL) UTF-16 code units; `lpdata` is None.
    #[allow(unsafe_code)]
    let res = unsafe {
        RegEnumValueW(
            key,
            idx,
            PWSTR(name_buf.as_mut_ptr()),
            &mut name_len,
            None,
            None,
            None,
            None,
        )
    };
    if res == ERROR_NO_MORE_ITEMS || res.is_err() {
        return None;
    }
    let slice = name_buf.get(..name_len as usize)?;
    Some(String::from_utf16_lossy(slice))
}

#[cfg(windows)]
fn query_recent_project_value(
    key: windows::Win32::System::Registry::HKEY,
    value_name: &str,
) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{
        REG_BINARY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    let wide_name: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut val_type = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;
    // SAFETY: First call queries byte length for `wide_name`.
    #[allow(unsafe_code)]
    let size_res = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        )
    };
    if size_res.is_err() || byte_len == 0 || byte_len > 16_384 {
        return None;
    }

    let mut buf = vec![0u8; byte_len as usize];
    let mut actual_len = byte_len;
    // SAFETY: `buf` has capacity `actual_len` bytes.
    #[allow(unsafe_code)]
    let read_res = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut actual_len),
        )
    };
    if read_res.is_err() {
        return None;
    }

    let bytes = buf.get(..actual_len as usize)?;
    if val_type == REG_BINARY {
        decode_raw_project_path_bytes(bytes, false)
    } else if val_type == REG_SZ || val_type == REG_EXPAND_SZ {
        decode_raw_project_path_bytes(bytes, true)
    } else {
        None
    }
}

fn decode_raw_project_path_bytes(bytes: &[u8], is_utf16: bool) -> Option<PathBuf> {
    let raw = if is_utf16 {
        let (pairs, _) = bytes.as_chunks::<2>();
        let mut units = Vec::with_capacity(pairs.len());
        for &pair in pairs {
            let ch = u16::from_le_bytes(pair);
            if ch == 0 {
                break;
            }
            units.push(ch);
        }
        String::from_utf16_lossy(&units)
    } else {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    };

    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if cfg!(windows) {
        trimmed.replace('/', "\\")
    } else {
        trimmed.to_owned()
    };
    Some(PathBuf::from(normalized))
}

#[cfg(test)]
mod tests {
    use super::decode_raw_project_path_bytes;

    #[test]
    fn decodes_utf8_and_utf16_recent_project_paths() {
        let utf8 = b"D:/develop/tc-project/projects/tc-client\0";
        let p1 = decode_raw_project_path_bytes(utf8, false).unwrap();
        assert!(!p1.as_os_str().is_empty());

        let utf16_bytes: Vec<u8> = "E:/games/DemoProject\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let p2 = decode_raw_project_path_bytes(&utf16_bytes, true).unwrap();
        assert!(!p2.as_os_str().is_empty());
    }
}
