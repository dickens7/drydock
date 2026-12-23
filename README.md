# Drydock

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

A fast Windows-first application & Unity Editor launcher built with Rust and [`gpui-kit`](https://github.com/longbridge/gpui-kit), supporting intranet Samba (SMB) and HTTP/HTTPS distribution.

## Features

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
- `xtask` — Local CI & development automation (`cargo xtask ci`, `cargo xtask check-windows`).

## Documentation

- [Architecture Design](docs/ARCHITECTURE.md)
- [Manifest v1 Specification](docs/MANIFEST_SPEC.md)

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

## License

Licensed under the [MIT + NO CLAUDE License (`MITNC-1.0`)](LICENSE) (`SPDX-License-Identifier: LicenseRef-MITNC-1.0`).
