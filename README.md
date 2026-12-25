# Drydock

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

Drydock brings application distribution, Unity Editor management and device collaboration together on Windows. Its native Mac companion shares a keyboard, mouse, clipboard and files with trusted computers. Both clients build from this Rust workspace and use the same FreeSync service and protocol.

## Features

- **FreeSync device collaboration** lets trusted Windows and Mac computers share input, clipboard offers and files. Assign individual Windows monitors to the edges of a Mac display, set trackpad speed per controller, or use a single display. See [setup and troubleshooting](docs/FREESYNC.md).

- **Everyday Workspace & Safer Operations**: Pinned/recent application views, independent discovery search, reliable SemVer/Unity upgrade detection, keyboard navigation, review-before-retry task recovery, dependency-aware module selection, and explicit uninstall confirmation. See the [workspace redesign notes](docs/UX_REDESIGN.md) for behavior and validation limits.
- **Multi-Source Distribution (SMB + HTTP + Local)**: Merges catalogs across all connected sources in priority order with source attribution badges, status/source/category filters, resume support, and non-intrusive Windows native SMB authentication (`WNetUseConnectionW`, zero `cmd`/`powershell`/`net use` invocation).
- **Spotlight-Style Quick Launcher (`Alt+Space`) & Pinyin Search**: Global hotkey popup (`global-hotkey`) searching Drydock apps, multi-version Unity projects, manually added local `.exe` tools, and Windows Start Menu shortcuts with native `.exe`/`.lnk` icon extraction, full Pinyin, initials, and polyphone matching plus recency/frequency ranking.
- **Native System Tray & Single-Instance Wakeup**: `tray-icon` + native context menu with recent apps quick-launch, configurable close-to-tray (`--minimized` silent startup), and automatic window restoration on relaunch.
- **Graphical Packager Mode (`drydock --pack`)**: Pass `--pack` (or `--packager`) to unlock the built-in graphical repository packager for `.exe`/`.zip`/`.tar.zst` apps, Unity folders, `catalog.json`, and Ed25519 self-update signing (sharing logic with `drydock-pack.exe` CLI).
- **Unity Editor + Multi-Version Projects**: Direct installation from official Unity NSIS `.exe` installers (`/S /D=<path>`) batched under a single UAC prompt via minimal `drydock-helper.exe`, companion `.zip`/`.tar.zst` modules (Android SDK/NDK/OpenJDK), automatic Unity Hub `modules.json` generation, and workspace-wide Unity project version matching (`ProjectSettings/ProjectVersion.txt`).
- **Standalone & Portable Self-Developed Apps**: First-class support for zero-install standalone `.exe` tools (`format: "raw-exe"`, drop-in atomic upgrades preserving sibling configs/logs) as well as multi-file `.zip`/`.tar.zst` bundles with `keep_paths` preservation.
- **Portable Mode & Per-App Custom Directories**: Automatic portable mode (`portable.txt` or `--portable` / `--root <PATH>`), native Windows folder/file pickers (`rfd`), per-app custom install paths, and Copy-First relocation.
- **Signed Launcher Self-Update**: Ed25519 verify-before-parse manifest checks, SHA256 + Ed25519 binary verification, Windows rename-while-running hot swap with automatic rollback.

## Workspace Layout

- `crates/drydock-manifest` — Manifest v1 schema (`catalog.json`, `launcher.json`, app manifests, `state.json`, `config.toml`), path safety, and Ed25519 signature verification.
- `crates/drydock-win` — Audited Windows Win32 integration (SMB WNet auth, `HeldFile` TOCTOU lock, `drydock-helper` elevation, `.lnk` shortcuts, native `.exe`/`.lnk` icon extraction, single-instance Mutex, self-update, registry/vswhere detection).
- `crates/drydock-transport` — Async `Transport` abstraction (`HttpTransport`, `SmbTransport`, `LocalDirTransport`) and multi-source manager.
- `crates/drydock-core` — Path layout, bounded download pool, serialized installer queue, Unity/Portable/Native installers, Copy-First relocation, self-updater, and event-driven `Engine`.
- `crates/drydock-ui` — Native desktop UI built with `gpui-kit` (`drydock` binary).
- `apps/drydock-helper` — Minimal elevated helper (`drydock-helper` binary) with `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`.
- `tools/drydock-pack` — CLI packager for generating manifests, signing catalogs/releases, and indexing repositories.
- `apps/drydock-mac` — Native Mac collaboration client with pairing, display layout, clipboard, transfers and diagnostics.
- `vendor/freesync` — Shared IPC, native adapters, protocol and the separately launched `freesyncd` service.
- `packaging` and `scripts` — Windows MSI and ZIP, plus native macOS PKG and DMG builds for Apple Silicon and Intel.
- `xtask` — Local CI & development automation (`cargo xtask ci`, `cargo xtask check-windows`).

## Documentation

- [GitHub Release subscriptions: install and update management](docs/GITHUB_RELEASES.md)

- [Architecture Design](docs/ARCHITECTURE.md)
- [Manifest v1 Specification](docs/MANIFEST_SPEC.md)
- [Modal workflows, card/list layouts and publishing management](docs/PUBLISHING_WORKBENCH.md)
- [Unity offline bundle import and publishing](docs/UNITY_OFFLINE_IMPORT.md)

## Workspace 07

Run `Start-Drydock.cmd` to open the desktop or `Start-Drydock.cmd -Pack` to open the publishing center. The launcher applies a verified pending build after all running instances exit. If a previous version is in the tray, finish any active tasks and exit it first. Select the version at the bottom right to copy the running build and its paths.

| Shortcut | Action |
| --- | --- |
| Ctrl+K | Open quick launch. In the popup Ctrl+1 through Ctrl+5 select everything, runnable apps, Unity projects, catalog apps or connected devices. |
| Ctrl+0 or Ctrl+9 | Open the dashboard or device manager. |
| Ctrl+F | Focus search in the library, catalog, Unity projects, local apps, or GitHub subscriptions. |
| Enter | In the library or catalog, review a single search match. In quick launch, activate the highlighted result. |
| Ctrl+B | Collapse or expand the sidebar when the window has room. Small windows use the icon rail automatically. |
| Ctrl+1 through Ctrl+6 | Go to installed apps, discovery, Unity, local apps, tasks, or settings. |
| Ctrl+7 or Ctrl+8 | Open GitHub subscriptions or the publishing center. |
| F5 | Refresh the current collaboration page or distribution sources on other pages. |
| Ctrl+Alt+Esc | Return keyboard and mouse control to this Windows device. |

Personal subscriptions and team recommendations are separate. To maintain recommendations, select a repository under **发布中心**, read its inventory, then open **团队推荐**. To subscribe for yourself, open **GitHub 订阅** and review the release asset and installation rules.

[Earlier workspace notes](docs/WORKSPACE03.md)

## Quick Start

Download the matching build for each device. On Windows, install the x86-64 MSI or extract the complete ZIP. On Mac, choose the arm64 build for Apple Silicon or x86_64 for Intel and install the PKG or drag Drydock from the DMG into Applications. These builds have no publisher certificate or Apple notarization. See [device setup, permissions and packaging](docs/FREESYNC.md).

[Build Drydock desktop](.github/workflows/build-desktop.yml) builds all three targets from the same commit on pushes to `main`, manual runs and `v*` tags. Only a tag push publishes a release after all package checks pass.

```bash
# Build installers on the corresponding host
pwsh -File scripts/package-windows.ps1
bash scripts/package-macos.sh

# Run the Mac client and its companion service from a development build
cargo build --locked -p drydock-mac -p freesyncd
cargo run --locked -p drydock-mac

# Run formatting, clippy, and workspace tests
cargo xtask ci

# Check Windows target compilation from Linux
cargo xtask check-windows

# Generate a repository manifest for a standalone .exe tool
cargo run -p drydock-pack -- portable \
  --id shader-checker \
  --name "Shader Checker" \
  --version 0.8.0 \
  --input ./ShaderChecker.exe \
  --out ./repo/apps/shader-checker

# Build the catalog index
cargo run -p drydock-pack -- catalog --repo-dir ./repo --name "Studio Repo"
```

## License

The Mac collaboration interface and bundled FreeSync code retain the [original copyright and license](vendor/freesync/LICENSE). Both installers include it as `LICENSE-FreeSync.txt`.

Licensed under the [MIT + NO CLAUDE License (`MITNC-1.0`)](LICENSE) (`SPDX-License-Identifier: LicenseRef-MITNC-1.0`).
