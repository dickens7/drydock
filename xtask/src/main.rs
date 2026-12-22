use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "xtask", about = "Drydock workspace automation tasks")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run fmt check, clippy, and unit/integration tests across the workspace
    Ci,
    /// Cross-check Windows-specific crates against x86_64-pc-windows-msvc
    CheckWindows,
    /// Run cargo fmt --all
    Fmt,
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    println!(">>> {program} {}", args.join(" "));
    let status = Command::new(program)
        .args(args)
        .status()
        .with_context(|| format!("failed to launch `{program}`"))?;
    if !status.success() {
        bail!(
            "command `{program} {}` failed with status {status}",
            args.join(" ")
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Cmd::Ci => {
            run("cargo", &["fmt", "--all", "--check"])?;
            run(
                "cargo",
                &["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],
            )?;
            run("cargo", &["test", "--workspace"])?;
        }
        Cmd::CheckWindows => {
            run(
                "cargo",
                &[
                    "clippy",
                    "--target",
                    "x86_64-pc-windows-msvc",
                    "-p",
                    "drydock-manifest",
                    "-p",
                    "drydock-win",
                    "-p",
                    "drydock-helper",
                    "--",
                    "-D",
                    "warnings",
                ],
            )?;
        }
        Cmd::Fmt => {
            run("cargo", &["fmt", "--all"])?;
        }
    }
    Ok(())
}
