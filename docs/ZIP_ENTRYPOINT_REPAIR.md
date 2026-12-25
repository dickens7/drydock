# WORKSPACE 05.2 - Repair a ZIP launch-path mismatch

A ZIP release's download name does not determine the name or location of its executable. A recipe such as `remote-mcp-client-windows-x86_64-pro.exe` is not proven by an asset called `remote-mcp-client-windows-x86_64-pro.zip`. The real ZIP may use another name or contain a parent directory. Do not blindly remove a directory level or rename a binary.

## User workflow

Open Publishing Center -> GitHub Release -> My subscriptions -> Edit rules / review asset. Editing retains the release previously accepted by that subscription; it does not silently load the newest release. Click **读取已下载 ZIP**. Drydock locates the existing SHA-256-named ZIP in its own download cache, verifies its size and digest against the selected release, and reads its directory metadata without extracting or executing a file.

The list shows actual EXE paths after the configured directory-strip count. Select the application's main executable with **用作启动文件**, review any configuration-preservation paths, acknowledge trust, and save the subscription. Reopen the installation confirmation before retrying. There is no need to unsubscribe or uninstall first. A list may include helper executables or uninstallers; Drydock does not guess which program to run.

When keeping strip_components=0, use the full archive-relative path, including any parent directory. Only change strip_components when the package layout warrants it; it can remove unrelated files from the installation if set incorrectly.

If there is no matching cached ZIP, the button returns an actionable error instead of silently downloading. It cannot inspect an EXE/MSI as a ZIP. If multiple assets match, the project/OS/architecture is wrong, the SHA-256 is unavailable or mismatched, or paths are unsafe, inspection fails closed.

## Install behavior

The installer still validates the declared executable in the fully extracted staging tree before modifying a previous installation. Missing-entrypoint errors now include actual extracted EXE paths (up to eight), helping both GitHub recipes and traditional repository manifests. There is no automatic substitution or silent execution of a discovered program. Existing rollback and data-preservation behavior is unchanged.

## Delivery

The user's current target/debug process is not stopped or overwritten during development. A verified UI/helper pair is staged under target/pending-update with a SHA-256 receipt. Start-Drydock.cmd continues to launch target/debug/drydock.exe. On the next invocation after all Drydock processes have exited, Start-Drydock.ps1 applies the prepared pair, keeping previous binaries under target/update-backups. It refuses replacement while any Drydock UI/helper process remains, serializes apply attempts, verifies hashes, and attempts rollback on failure. No application data or subscription file is changed by this build replacement.

## Verification limits

Tests use miniature ZIP fixtures only. The actual user-reported package, its cache and its launch filename were not accessible in the authorized project scope and were not guessed. No third-party executable was installed or run. Successful fixture tests do not constitute end-to-end validation of that real application's package.
