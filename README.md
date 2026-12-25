# Drydock

A fast Windows-first application & Unity Editor launcher built with Rust and [`gpui-kit`](https://github.com/longbridge/gpui-kit), supporting intranet Samba (SMB) and HTTP/HTTPS distribution.

## Features

- **Everyday Workspace & Safer Operations**: Pinned/recent application views, independent discovery search, reliable SemVer/Unity upgrade detection, keyboard navigation, review-before-retry task recovery, dependency-aware module selection, and explicit uninstall confirmation. See the [workspace redesign notes](docs/UX_REDESIGN.md) for behavior and validation limits.
- **Multi-Source Distribution (SMB + HTTP + Local)**: Merges catalogs across all connected sources in priority order with source attribution badges, status/source/category filters, resume support, and non-intrusive Windows native SMB authentication (`WNetUseConnectionW`, zero `cmd`/`powershell`/`net use` invocation).
- **Spotlight-Style Quick Launcher (`Alt+Space`) & Pinyin Search**: Global hotkey popup (`global-hotkey`) searching Drydock apps, manually added local `.exe` tools, and Windows Start Menu shortcuts with full Pinyin, initials, and polyphone matching plus recency/frequency ranking.
- **Native System Tray & Single-Instance Wakeup**: `tray-icon` + native context menu with recent apps quick-launch, configurable close-to-tray (`--minimized` silent startup), and automatic window restoration on relaunch.
- **Graphical Packager Mode (`drydock --pack`)**: Pass `--pack` (or `--packager`) to unlock the built-in graphical repository packager for `.exe`/`.zip`/`.tar.zst` apps, Unity folders, `catalog.json`, and Ed25519 self-update signing (sharing logic with `drydock-pack.exe` CLI).
- **Unity Editor + Modules**: Direct installation from official Unity NSIS `.exe` installers (`/S /D=<path>`) batched under a single UAC prompt via minimal `drydock-helper.exe`, plus companion `.zip`/`.tar.zst` modules (Android SDK/NDK/OpenJDK) and automatic Unity Hub `modules.json` generation.
- **Standalone & Portable Self-Developed Apps**: First-class support for zero-install standalone `.exe` tools (`format: "raw-exe"`, drop-in atomic upgrades preserving sibling configs/logs) as well as multi-file `.zip`/`.tar.zst` bundles with `keep_paths` preservation.
- **Portable Mode & Per-App Custom Directories**: Automatic portable mode (`portable.txt` or `--portable` / `--root <PATH>`), native Windows folder/file pickers (`rfd`), per-app custom install paths, and Copy-First relocation.
- **Signed Launcher Self-Update**: Ed25519 verify-before-parse manifest checks, SHA256 + Ed25519 binary verification, Windows rename-while-running hot swap with automatic rollback.

## Workspace Layout

- `crates/drydock-manifest` — Manifest v1 schema (`catalog.json`, `launcher.json`, app manifests, `state.json`, `config.toml`), path safety, and Ed25519 signature verification.
- `crates/drydock-win` — Audited Windows Win32 integration (SMB WNet auth, `HeldFile` TOCTOU lock, `drydock-helper` elevation, `.lnk` shortcuts, single-instance Mutex, self-update, registry/vswhere detection).
- `crates/drydock-transport` — Async `Transport` abstraction (`HttpTransport`, `SmbTransport`, `LocalDirTransport`) and multi-source manager.
- `crates/drydock-core` — Path layout, bounded download pool, serialized installer queue, Unity/Portable/Native installers, Copy-First relocation, self-updater, and event-driven `Engine`.
- `crates/drydock-ui` — Native desktop UI built with `gpui-kit` (`drydock` binary).
- `apps/drydock-helper` — Minimal elevated helper (`drydock-helper` binary) with `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`.
- `tools/drydock-pack` — CLI packager for generating manifests, signing catalogs/releases, and indexing repositories.
- `xtask` — Local CI & development automation (`cargo xtask ci`, `cargo xtask check-windows`).

## Documentation

- [GitHub Release subscriptions: install and update management](docs/GITHUB_RELEASES.md)

- [Architecture Design](docs/ARCHITECTURE.md)
- [Manifest v1 Specification](docs/MANIFEST_SPEC.md)
- [Modal workflows, card/list layouts and publishing management](docs/PUBLISHING_WORKBENCH.md)
- [Unity offline bundle import and publishing](docs/UNITY_OFFLINE_IMPORT.md)

## Workspace 03

Launch the current desktop build with `Start-Drydock.cmd` (or `Start-Drydock.cmd -Pack` for publishing). The launcher warns about older running instances instead of silently showing them. The canonical executable is `target/debug/drydock.exe`; the title bar identifies this design as **WORKSPACE 03**.

See [Workspace 03 design and interaction notes](docs/WORKSPACE03.md).

## Quick Start

```bash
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
