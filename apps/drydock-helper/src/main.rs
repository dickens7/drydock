#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use clap::Parser;
use drydock_win::{
    BatchExecutionReport, ElevatedBatchPlan, ElevatedStep, ElevatedStepKind, HeldFile, StepOutcome,
};

#[derive(Parser)]
#[command(
    name = "drydock-helper",
    about = "Minimal elevated installer helper for Drydock"
)]
struct Cli {
    /// Path to JSON batch execution plan
    #[arg(long)]
    plan: PathBuf,
}

/// Restricts DLL search order to `System32` immediately on startup so an elevated helper
/// can never be hijacked by DLLs placed in a user-writable folder.
#[cfg(windows)]
fn lock_dll_search_order() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};

    // SAFETY: Calling `SetDefaultDllDirectories` with a standard constant before any
    // dynamic loading happens.
    #[allow(unsafe_code)]
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

#[cfg(not(windows))]
fn lock_dll_search_order() {}

fn execute_step(step: &ElevatedStep) -> StepOutcome {
    // Re-open with non-modifiable sharing and re-verify SHA-256 right before spawning.
    let held = match HeldFile::open_and_verify(&step.installer_path, &step.expected_sha256) {
        Ok(h) => h,
        Err(e) => {
            return StepOutcome {
                label: step.label.clone(),
                exit_code: None,
                success: false,
                error: Some(format!("integrity verification failed before execution: {e}")),
            };
        }
    };

    let status_res = match &step.step_kind {
        ElevatedStepKind::Nsis {
            silent_args,
            dir_flag_prefix,
            target_dir,
        } => run_nsis_installer(held.path(), silent_args, dir_flag_prefix, target_dir),
        ElevatedStepKind::Exe { args } => Command::new(held.path()).args(args).status(),
        ElevatedStepKind::Msi { args } => {
            let mut cmd = Command::new("msiexec.exe");
            cmd.arg("/i").arg(held.path()).args(args);
            cmd.status()
        }
    };

    drop(held);

    match status_res {
        Ok(status) => {
            let code = status.code();
            let ok = code.is_some_and(|c| step.success_exit_codes.contains(&c));
            StepOutcome {
                label: step.label.clone(),
                exit_code: code,
                success: ok,
                error: if ok {
                    None
                } else {
                    Some(format!(
                        "installer exited with unexpected code {code:?} (expected {:?})",
                        step.success_exit_codes
                    ))
                },
            }
        }
        Err(e) => StepOutcome {
            label: step.label.clone(),
            exit_code: None,
            success: false,
            error: Some(format!("failed to execute installer: {e}")),
        },
    }
}

/// Invokes an NSIS silent installer ensuring `/D=<path>` is the final argument and NEVER
/// wrapped in quotes (a strict NSIS parser requirement, even when the path contains spaces).
fn run_nsis_installer(
    installer_path: &std::path::Path,
    silent_args: &[String],
    dir_flag_prefix: &str,
    target_dir: &std::path::Path,
) -> std::io::Result<std::process::ExitStatus> {
    let mut cmd = Command::new(installer_path);
    for arg in silent_args {
        cmd.arg(arg);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // NSIS requires `/D=C:\Path With Spaces` as the last raw token without surrounding quotes.
        cmd.raw_arg(format!("{dir_flag_prefix}{}", target_dir.display()));
    }
    #[cfg(not(windows))]
    {
        cmd.arg(format!("{dir_flag_prefix}{}", target_dir.display()));
    }

    cmd.status()
}

fn main() -> ExitCode {
    lock_dll_search_order();

    let cli = Cli::parse();
    let plan_bytes = match fs::read(&cli.plan) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("failed to read plan `{}`: {e}", cli.plan.display());
            return ExitCode::FAILURE;
        }
    };
    let plan: ElevatedBatchPlan = match serde_json::from_slice(&plan_bytes) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("failed to parse plan JSON: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut outcomes = Vec::with_capacity(plan.steps.len());
    let mut all_succeeded = true;

    for step in &plan.steps {
        let outcome = execute_step(step);
        let failed = !outcome.success;
        outcomes.push(outcome);
        if failed {
            all_succeeded = false;
            break;
        }
    }

    let report = BatchExecutionReport {
        outcomes,
        all_succeeded,
    };

    if let Ok(json) = serde_json::to_vec_pretty(&report) {
        let _ = fs::write(&plan.report_path, json);
    }

    if all_succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
