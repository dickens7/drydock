use std::io;

use crate::error::WinError;

/// High-level classification of Windows SMB/WNet error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmbErrorKind {
    AuthRequired,
    CredentialConflict,
    Cancelled,
    Unreachable,
    Other(u32),
}

/// Classifies a Win32 error code returned by SMB file access or WNet APIs.
pub fn classify_win32_error(code: u32) -> SmbErrorKind {
    match code {
        // ERROR_ACCESS_DENIED, ERROR_INVALID_PASSWORD, ERROR_NO_SUCH_LOGON_SESSION,
        // ERROR_LOGON_FAILURE, ERROR_BAD_USERNAME, ERROR_LOGON_TYPE_NOT_GRANTED
        5 | 86 | 1312 | 1326 | 1385 | 2202 => SmbErrorKind::AuthRequired,
        // ERROR_SESSION_CREDENTIAL_CONFLICT
        1219 => SmbErrorKind::CredentialConflict,
        // ERROR_CANCELLED
        1223 => SmbErrorKind::Cancelled,
        // ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_NETWORK_UNREACHABLE,
        // ERROR_HOST_UNREACHABLE, ERROR_REM_NOT_LIST, ERROR_SEM_TIMEOUT
        51 | 53 | 67 | 121 | 1231 | 1232 => SmbErrorKind::Unreachable,
        other => SmbErrorKind::Other(other),
    }
}

/// Classifies a `std::io::Error` encountered when probing/reading a UNC path.
pub fn classify_io_error(err: &io::Error) -> SmbErrorKind {
    if let Some(raw) = err.raw_os_error()
        && let Ok(code) = u32::try_from(raw)
    {
        return classify_win32_error(code);
    }
    match err.kind() {
        io::ErrorKind::PermissionDenied => SmbErrorKind::AuthRequired,
        io::ErrorKind::NotFound | io::ErrorKind::TimedOut | io::ErrorKind::ConnectionRefused => {
            SmbErrorKind::Unreachable
        }
        _ => SmbErrorKind::Other(0),
    }
}

/// Extracts the UNC share root `\\host\share` from a UNC path such as
/// `\\10.0.0.10\drydock-repo\catalog.json`.
pub fn extract_smb_share_root(unc_path: &str) -> Option<String> {
    let trimmed = unc_path.trim().trim_start_matches(['\\', '/']);
    let mut parts = trimmed.split(['\\', '/']).filter(|s| !s.is_empty());
    let host = parts.next()?;
    let share = parts.next()?;
    Some(format!("\\\\{host}\\{share}"))
}

/// Launches the native Windows Security credential dialog for `share` (`\\host\share`)
/// using `WNetUseConnectionW` with `lpLocalName = NULL` (no drive-letter mapping) and
/// `CONNECT_INTERACTIVE | CONNECT_PROMPT`.
///
/// Never spawns `net.exe`, `cmd.exe`, or `powershell.exe`.
#[cfg(windows)]
pub fn prompt_native_smb_login(share: &str) -> Result<(), WinError> {
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, NO_ERROR};
    use windows::Win32::NetworkManagement::WNet::{
        CONNECT_INTERACTIVE, CONNECT_PROMPT, NETRESOURCEW, RESOURCETYPE_DISK, WNetUseConnectionW,
    };
    use windows::core::{PCWSTR, PWSTR};

    let share_root = extract_smb_share_root(share).unwrap_or_else(|| share.to_owned());
    let mut wide_remote: Vec<u16> = share_root.encode_utf16().chain(std::iter::once(0)).collect();

    let net_resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpRemoteName: PWSTR(wide_remote.as_mut_ptr()),
        ..Default::default()
    };

    // SAFETY: `wide_remote` is NUL-terminated and outlives the `WNetUseConnectionW` call.
    // All optional pointers are NULL as permitted by the Win32 WNetUseConnectionW contract.
    #[allow(unsafe_code)]
    let result = unsafe {
        WNetUseConnectionW(
            HWND::default(),
            &net_resource,
            PCWSTR::null(),
            PCWSTR::null(),
            CONNECT_INTERACTIVE | CONNECT_PROMPT,
            PWSTR::null(),
            None,
            None,
        )
    };

    if result == NO_ERROR {
        return Ok(());
    }
    if result == ERROR_CANCELLED {
        return Err(WinError::SmbLoginCancelled);
    }

    match classify_win32_error(result.0) {
        SmbErrorKind::AuthRequired => Err(WinError::SmbAuthRequired { share: share_root }),
        SmbErrorKind::CredentialConflict => Err(WinError::SmbCredentialConflict { share: share_root }),
        SmbErrorKind::Cancelled => Err(WinError::SmbLoginCancelled),
        SmbErrorKind::Unreachable => Err(WinError::SmbUnreachable {
            share: share_root,
            code: result.0,
        }),
        SmbErrorKind::Other(code) => Err(WinError::Win32 {
            api: "WNetUseConnectionW",
            code,
            message: format!("failed to connect to `{share_root}`"),
        }),
    }
}

#[cfg(not(windows))]
pub fn prompt_native_smb_login(_share: &str) -> Result<(), WinError> {
    Err(WinError::UnsupportedPlatform)
}

/// Disconnects an existing SMB session for `share` (`\\host\share`) to resolve Win32
/// error 1219 (`ERROR_SESSION_CREDENTIAL_CONFLICT`).
#[cfg(windows)]
pub fn disconnect_smb_share(share: &str) -> Result<(), WinError> {
    use windows::Win32::Foundation::{ERROR_NOT_CONNECTED, NO_ERROR};
    use windows::Win32::NetworkManagement::WNet::{CONNECT_UPDATE_PROFILE, WNetCancelConnection2W};
    use windows::core::PCWSTR;

    let share_root = extract_smb_share_root(share).unwrap_or_else(|| share.to_owned());
    let wide_remote: Vec<u16> = share_root.encode_utf16().chain(std::iter::once(0)).collect();

    // SAFETY: `wide_remote` is NUL-terminated and valid for the duration of the call.
    #[allow(unsafe_code)]
    let result =
        unsafe { WNetCancelConnection2W(PCWSTR(wide_remote.as_ptr()), CONNECT_UPDATE_PROFILE, true) };

    if result == NO_ERROR || result == ERROR_NOT_CONNECTED {
        return Ok(());
    }
    Err(WinError::Win32 {
        api: "WNetCancelConnection2W",
        code: result.0,
        message: format!("failed to disconnect `{share_root}`"),
    })
}

#[cfg(not(windows))]
pub fn disconnect_smb_share(_share: &str) -> Result<(), WinError> {
    Err(WinError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_unc_share_root() {
        assert_eq!(
            extract_smb_share_root(r"\\10.0.0.10\drydock-repo\apps\unity\manifest.json").as_deref(),
            Some(r"\\10.0.0.10\drydock-repo")
        );
        assert_eq!(
            extract_smb_share_root(r"\\nas\share").as_deref(),
            Some(r"\\nas\share")
        );
        assert_eq!(extract_smb_share_root(r"\\only-host"), None);
    }

    #[test]
    fn classifies_key_win32_smb_codes() {
        assert_eq!(classify_win32_error(5), SmbErrorKind::AuthRequired);
        assert_eq!(classify_win32_error(1326), SmbErrorKind::AuthRequired);
        assert_eq!(classify_win32_error(1219), SmbErrorKind::CredentialConflict);
        assert_eq!(classify_win32_error(1223), SmbErrorKind::Cancelled);
        assert_eq!(classify_win32_error(53), SmbErrorKind::Unreachable);
    }
}
