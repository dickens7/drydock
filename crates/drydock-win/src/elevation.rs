use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::WinError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ElevatedStepKind {
    /// NSIS silent installer (`/S` + unquoted final `/D=<target_dir>`).
    Nsis {
        silent_args: Vec<String>,
        dir_flag_prefix: String,
        target_dir: PathBuf,
    },
    /// Generic EXE silent installer with explicit arguments.
    Exe { args: Vec<String> },
    /// Windows Installer `.msi` invoked directly via `msiexec.exe`.
    Msi { args: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedStep {
    pub label: String,
    pub installer_path: PathBuf,
    pub expected_sha256: String,
    pub step_kind: ElevatedStepKind,
    pub success_exit_codes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedBatchPlan {
    pub steps: Vec<ElevatedStep>,
    pub report_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepOutcome {
    pub label: String,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchExecutionReport {
    pub outcomes: Vec<StepOutcome>,
    pub all_succeeded: bool,
}

/// Locates `drydock-helper.exe` next to the currently running executable.
pub fn locate_helper_exe() -> Result<PathBuf, WinError> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| WinError::ElevationFailed("cannot resolve current_exe directory".into()))?;
    let name = if cfg!(windows) {
        "drydock-helper.exe"
    } else {
        "drydock-helper"
    };
    let helper = dir.join(name);
    if !helper.is_file() {
        return Err(WinError::HelperNotFound {
            path: helper.display().to_string(),
        });
    }
    Ok(helper)
}

/// Launches `drydock-helper.exe` elevated once via `ShellExecuteExW` (`runas` verb)
/// to execute a validated batch of system installers serially.
///
/// Caller MUST hold `HeldFile` guards for every installer in `plan` until this function returns.
#[cfg(windows)]
pub fn run_elevated_batch(
    helper_exe: &Path,
    plan_file: &Path,
    report_path: &Path,
) -> Result<BatchExecutionReport, WinError> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_FAILED};
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{PCWSTR, w};

    if !helper_exe.is_file() {
        return Err(WinError::HelperNotFound {
            path: helper_exe.display().to_string(),
        });
    }

    let wide_file: Vec<u16> = helper_exe
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params = format!("--plan \"{}\"", plan_file.display());
    let wide_params: Vec<u16> = params.encode_utf16().chain(std::iter::once(0)).collect();

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: PCWSTR(wide_params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    // SAFETY: `wide_file` and `wide_params` are NUL-terminated and live until after
    // `ShellExecuteExW` returns. The returned `hProcess` handle is explicitly closed below.
    #[allow(unsafe_code)]
    let launched = unsafe { ShellExecuteExW(&mut sei) };
    if let Err(err) = launched {
        return Err(WinError::ElevationFailed(format!(
            "ShellExecuteExW(runas) failed or UAC cancelled: {err}"
        )));
    }

    let process = sei.hProcess;
    if !process.is_invalid() {
        // SAFETY: `process` is a valid process handle returned by `ShellExecuteExW`.
        #[allow(unsafe_code)]
        let wait_res = unsafe { WaitForSingleObject(process, INFINITE) };
        let mut exit_code: u32 = 1;
        // SAFETY: `process` is valid until `CloseHandle` below.
        #[allow(unsafe_code)]
        let _ = unsafe { GetExitCodeProcess(process, &mut exit_code) };
        // SAFETY: closing our owned process handle once.
        #[allow(unsafe_code)]
        let _ = unsafe { CloseHandle(process) };

        if wait_res == WAIT_FAILED {
            return Err(WinError::ElevationFailed(
                "WaitForSingleObject on drydock-helper failed".into(),
            ));
        }
        if !report_path.is_file() && exit_code != 0 {
            return Err(WinError::ElevationFailed(format!(
                "drydock-helper exited with code {exit_code} without writing a report"
            )));
        }
    }

    let report_bytes = std::fs::read(report_path)?;
    let report: BatchExecutionReport = serde_json::from_slice(&report_bytes)
        .map_err(|e| WinError::ElevationFailed(format!("invalid helper report JSON: {e}")))?;
    Ok(report)
}

#[cfg(not(windows))]
pub fn run_elevated_batch(
    helper_exe: &Path,
    plan_file: &Path,
    report_path: &Path,
) -> Result<BatchExecutionReport, WinError> {
    // Non-Windows fallback invokes the helper directly for local integration testing.
    let status = std::process::Command::new(helper_exe)
        .arg("--plan")
        .arg(plan_file)
        .status()?;
    if !report_path.is_file() {
        return Err(WinError::ElevationFailed(format!(
            "helper exited with {status} without writing report"
        )));
    }
    let report_bytes = std::fs::read(report_path)?;
    serde_json::from_slice(&report_bytes)
        .map_err(|e| WinError::ElevationFailed(format!("invalid helper report JSON: {e}")))
}
