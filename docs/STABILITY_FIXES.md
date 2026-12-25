# WORKSPACE 05.1 — startup, reinstall and compact-window fixes

## Scope and evidence

This change addresses concrete source/build defects and adds diagnostics for the reported crash. The remote tool was not authorized to read the standard user's AppData directory, so the original user's crash log was not inspected. Do not equate passing isolated regression tests with identifying that original crash. The production app, installed software and shared repository were not stopped, reinstalled, removed or reset.

An isolated `target/stability-preview` root contains a marked UI preview, a local-only fixture repository, a harmless compiled Rust executable and miniature valid/invalid ZIPs. No vendor installer or activation script is executed.

## Installation and launch

The old `target/github-nav-build/debug` directory contained only the UI executable; elevated installation requires `drydock-helper.exe` next to the running executable. The canonical build command is now:

```powershell
cargo build -p drydock-ui -p drydock-helper --offline
```

`Start-Drydock.cmd` delegates to a script that launches `target/debug/drydock.exe` and requires its companion helper. It never forcibly exits an existing instance, and does not change standard/portable data-directory selection.

Unity NSIS and elevated native installation preflight the helper before download. System-installer records without a launch path route users to local application discovery instead of trying to launch a nonexistent managed executable. Missing/locked launch targets now provide actionable errors and write the application ID and OS failure to the session log.

ZIP reinstall prepares a sibling staging tree on the same volume, validates the declared executable, preserves the specified configuration paths, then swaps directories. Failed validation leaves the previous installation untouched. Failed replacement attempts rollback, and a failed rollback retains the complete previous tree at an explicitly reported recovery path. Leftover recovery directories are not silently deleted on startup. The worker is supervised so a Rust task panic resolves to an error rather than an indefinitely active installation task. This is not a claim that native installers or process termination can be rolled back.

## Startup diagnostics

Standard logs: `%LOCALAPPDATA%\Drydock\logs`. Portable or explicit-root mode: `<root>\data\logs`. The sidebar has an **打开日志** action; **版本与路径** copies the actual data/log directory.

Each session has a timestamp/PID log, bounded to 16 MiB. Twenty session logs are retained. Rust panics write a separate `panic-*.log` with a backtrace. OS-level termination, access violations and power failure are not guaranteed to produce a Rust panic report. Logs are local and are not uploaded automatically; no environment or command-line dump is collected.

Fatal engine/runtime startup errors now produce a native error dialog instead of only printing to an invisible console. Invalid optional GitHub subscription cache data places only that subsystem in read-only recovery. The original file is kept byte-for-byte, and writes are blocked until the file is repaired and the app is restarted. Config/state files are never reset as a recovery shortcut.

## Responsive layout

Supported minimum viewport is 800×560 logical pixels. Short/narrow windows use a compact sidebar with smaller navigation spacing and a collapsed repository-status footer. Main content and modal bodies have bounded, independent vertical scrolling, nonshrinking document contents and zero-minimum flex widths. Card actions and relevant form rows wrap. Modal close mutations are deferred and generation-checked so a closing old dialog cannot clear a new confirmation. Install confirmations render the reviewed manifest instead of a newly refreshed manifest.

## Verification artifacts

- `target/stability-tests-final.log`: final offline workspace tests.
- `target/stability-verification.json`: fail-fast format, strict Clippy and UI/helper build checks.
- `target/stability-preview/screenshots`: actual isolated-window captures.
- `target/stability-preview/data/logs`: session traces from the isolated runs.

Production SMB authentication, real Unity/UAC installers and the original inaccessible crash log remain outside this validation scope.
