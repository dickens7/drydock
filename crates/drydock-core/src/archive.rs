use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use drydock_manifest::ArtifactFormat;
use sha2::{Digest, Sha256};

use crate::error::CoreError;

/// Computes lowercase hex SHA-256 of a file using streaming 64 KiB reads.
pub fn compute_file_sha256(path: &Path) -> Result<String, CoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn verify_file_sha256(path: &Path, expected: &str) -> Result<(), CoreError> {
    let actual = compute_file_sha256(path)?;
    if !actual.eq_ignore_ascii_case(expected.trim()) {
        return Err(CoreError::ChecksumMismatch {
            file: path.display().to_string(),
            expected: expected.trim().to_ascii_lowercase(),
            actual,
        });
    }
    Ok(())
}

/// Safely extracts a `.zip` or `.tar.zst` archive into `dest_dir`, stripping up to
/// `strip_components` leading path segments and rejecting any Zip-Slip traversal or symlinks.
/// Returns the list of extracted relative file paths.
pub fn extract_archive(
    archive_path: &Path,
    format: ArtifactFormat,
    dest_dir: &Path,
    strip_components: usize,
) -> Result<Vec<String>, CoreError> {
    fs::create_dir_all(dest_dir)?;
    match format {
        ArtifactFormat::Zip => extract_zip(archive_path, dest_dir, strip_components),
        ArtifactFormat::TarZst => extract_tar_zst(archive_path, dest_dir, strip_components),
        other => Err(CoreError::Archive(format!(
            "unsupported archive format `{other:?}` for extraction"
        ))),
    }
}

fn sanitize_archive_entry(raw: &Path, strip_components: usize) -> Result<Option<PathBuf>, CoreError> {
    let mut clean = Vec::new();
    for comp in raw.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::Archive(format!(
                    "archive entry `{}` attempts unsafe path traversal",
                    raw.display()
                )));
            }
        }
    }
    if clean.len() <= strip_components {
        return Ok(None);
    }
    let mut rel = PathBuf::new();
    for seg in clean.into_iter().skip(strip_components) {
        rel.push(seg);
    }
    Ok(Some(rel))
}

fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
) -> Result<Vec<String>, CoreError> {
    let file = File::open(archive_path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| CoreError::Archive(format!("zip open failed: {e}")))?;
    let mut extracted = Vec::new();

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(format!("zip entry error: {e}")))?;

        let Some(enclosed) = entry.enclosed_name() else {
            return Err(CoreError::Archive(format!(
                "zip entry `{}` has unsafe path",
                entry.name()
            )));
        };
        let Some(rel) = sanitize_archive_entry(&enclosed, strip_components)? else {
            continue;
        };
        let out_path = dest_dir.join(&rel);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if entry.is_symlink() {
            return Err(CoreError::Archive(format!(
                "refusing symlink entry `{}` inside zip archive",
                entry.name()
            )));
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        io::copy(&mut entry, &mut out_file)?;
        extracted.push(rel.to_string_lossy().replace('\\', "/"));
    }

    Ok(extracted)
}

fn extract_tar_zst(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
) -> Result<Vec<String>, CoreError> {
    let file = File::open(archive_path)?;
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| CoreError::Archive(format!("zstd decoder init failed: {e}")))?;
    let mut archive = tar::Archive::new(decoder);
    let mut extracted = Vec::new();

    for entry_res in archive
        .entries()
        .map_err(|e| CoreError::Archive(format!("tar entries error: {e}")))?
    {
        let mut entry = entry_res.map_err(|e| CoreError::Archive(format!("tar entry read error: {e}")))?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(CoreError::Archive(
                "refusing symlink/hardlink entry inside tar.zst archive".into(),
            ));
        }

        let path = entry
            .path()
            .map_err(|e| CoreError::Archive(format!("invalid tar entry path: {e}")))?;
        let Some(rel) = sanitize_archive_entry(&path, strip_components)? else {
            continue;
        };
        let out_path = dest_dir.join(&rel);

        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if !entry_type.is_file() {
            continue;
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        io::copy(&mut entry, &mut out_file)?;
        extracted.push(rel.to_string_lossy().replace('\\', "/"));
    }

    Ok(extracted)
}
