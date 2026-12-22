# Drydock

A fast Windows-first application & Unity Editor launcher built with Rust and [`gpui-kit`](https://github.com/longbridge/gpui-kit), supporting intranet Samba (SMB) and HTTP/HTTPS distribution.

## Features

- **Dual Distribution Sources (SMB + HTTP)**: Priority-ordered multi-source catalog with automatic fallback, resume support, and non-intrusive SMB authentication (UI status banner + Windows native credential dialog via `WNetUseConnectionW`, zero `cmd`/`powershell`/`net use` invocation).
- **Unity Editor + Modules**: Direct installation from official Unity NSIS `.exe` installers (`/S /D=<path>`) batched under a single UAC prompt via minimal `drydock-helper.exe`, plus companion `.zip`/`.tar.zst` modules (Android SDK/NDK/OpenJDK) and automatic Unity Hub `modules.json` generation.
- **Standalone & Portable Self-Developed Apps**: First-class support for zero-install standalone `.exe` tools (`format: "raw-exe"`, drop-in atomic upgrades preserving sibling configs/logs) as well as multi-file `.zip`/`.tar.zst` bundles with `keep_paths` preservation.
- **Portable Mode & Per-App Custom Directories**: Automatic portable mode (`portable.txt` or `--portable` / `--root <PATH>`) keeping all data and apps under one configurable root, plus per-app custom install path selection and Copy-First relocation.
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
