#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use drydock_core::packager::{
    LauncherPackOptions, PortablePackOptions, build_catalog, generate_keypair, pack_launcher, pack_portable,
    pack_unity, sign_file,
};

#[derive(Parser)]
#[command(
    name = "drydock-pack",
    about = "Drydock repository packager, manifest generator, and Ed25519 signing tool"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate a new Ed25519 release signing keypair
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Produce a detached `<file>.sig` Ed25519 signature for any file
    Sign {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        file: PathBuf,
    },
    /// Publish a portable application from an executable, archive, or installed application directory
    Portable {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        /// Path to an application directory, `.exe`, `.zip`, or `.tar.zst` artifact
        #[arg(long)]
        input: PathBuf,
        /// Startup executable relative to the app directory, required for directory input
        /// (defaults to the input filename for `.exe`, or `<id>.exe` for an archive)
        #[arg(long)]
        entrypoint: Option<String>,
        /// Relative default subdirectory under install root (defaults to `Tools/<id>`)
        #[arg(long)]
        subdir: Option<String>,
        /// Optional app category (e.g. Tools, Art, Debug)
        #[arg(long)]
        category: Option<String>,
        /// Optional short summary displayed on app cards
        #[arg(long)]
        summary: Option<String>,
        /// Comma-separated tags for search
        #[arg(long, default_value = "")]
        tags: String,
        /// Output app directory inside the repo (e.g. `./repo/apps/shader-checker`)
        #[arg(long)]
        out: PathBuf,
        /// Release notes text
        #[arg(long, default_value = "")]
        notes: String,
    },
    /// Scan a folder containing official Unity NSIS `.exe` installers & SDK/NDK/JDK `.zip`s
    /// and generate `manifest.json`
    Unity {
        #[arg(long)]
        version: String,
        #[arg(long)]
        changeset: Option<String>,
        /// Folder containing official UnitySetup64*.exe and module files
        #[arg(long)]
        dir: PathBuf,
    },
    /// Generate signed `launcher.json` + `launcher.json.sig` for self-updates
    Launcher {
        #[arg(long)]
        version: String,
        #[arg(long, default_value = "stable")]
        channel: String,
        #[arg(long, default_value = "windows-x86_64")]
        platform: String,
        #[arg(long)]
        launcher_exe: PathBuf,
        #[arg(long)]
        helper_exe: Option<PathBuf>,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        mandatory: bool,
        #[arg(long, default_value = "")]
        notes: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Scan `<repo-dir>/apps/*/manifest.json` and write `<repo-dir>/catalog.json`
    Catalog {
        #[arg(long)]
        repo_dir: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        sign_key: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Keygen { out } => {
            let res = generate_keypair(&out)?;
            println!("Generated Ed25519 keypair:");
            println!("  Private key (KEEP SECRET): {}", res.private_key_path.display());
            println!("  Public key:                {}", res.public_key_path.display());
            println!(
                "  Rust const EMBEDDED_UPDATE_PUBLIC_KEY: [u8; 32] = {:?};",
                res.public_key_bytes
            );
        }
        Cmd::Sign { key, file } => {
            let sig_path = sign_file(&key, &file)?;
            println!("Wrote signature to {}", sig_path.display());
        }
        Cmd::Portable {
            id,
            name,
            version,
            input,
            entrypoint,
            subdir,
            category,
            summary,
            tags,
            out,
            notes,
        } => {
            let tag_list = tags
                .split([',', '，', ' '])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let path = pack_portable(&PortablePackOptions {
                id,
                name,
                version,
                input,
                entrypoint,
                subdir,
                category,
                summary,
                tags: tag_list,
                out_dir: out,
                notes,
            })?;
            println!("Wrote {}", path.display());
        }
        Cmd::Unity {
            version,
            changeset,
            dir,
        } => {
            let path = pack_unity(&version, changeset, &dir)?;
            println!("Wrote Unity manifest to {}", path.display());
        }
        Cmd::Launcher {
            version,
            channel,
            platform,
            launcher_exe,
            helper_exe,
            key,
            mandatory,
            notes,
            out,
        } => {
            let (json_path, sig_path) = pack_launcher(&LauncherPackOptions {
                version,
                channel,
                platform,
                launcher_exe,
                helper_exe,
                key_path: key,
                mandatory,
                notes,
                out_dir: out,
            })?;
            println!("Wrote {} and {}", json_path.display(), sig_path.display());
        }
        Cmd::Catalog {
            repo_dir,
            name,
            sign_key,
        } => {
            let (out_path, count) = build_catalog(&repo_dir, &name, sign_key.as_deref())?;
            println!("Wrote {} ({count} apps)", out_path.display());
        }
    }
    Ok(())
}
