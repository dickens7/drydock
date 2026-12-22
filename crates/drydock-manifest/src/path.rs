use crate::error::ManifestError;

/// Resolved target of a manifest `url` / `manifest` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedTarget {
    /// Clean forward-slash relative path from repository root (no leading slash, no `..`).
    RepoRelative(String),
    /// Explicit external HTTP/HTTPS URL override.
    AbsoluteUrl(String),
}

/// Validates an app identifier (`^[a-z0-9][a-z0-9._-]{1,63}$`).
pub fn validate_app_id(id: &str) -> Result<(), ManifestError> {
    let bytes = id.as_bytes();
    if !(2..=64).contains(&bytes.len()) {
        return Err(ManifestError::InvalidAppId(id.to_owned()));
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(ManifestError::InvalidAppId(id.to_owned()));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ManifestError::InvalidAppId(id.to_owned()));
    }
    Ok(())
}

/// Validates a relative path and normalizes separators to `/`.
/// Rejects empty paths, absolute paths, Windows drive letters, NUL bytes, and `..` traversal.
pub fn validate_rel_path(path: &str) -> Result<String, ManifestError> {
    if path.is_empty() || path.contains('\0') {
        return Err(ManifestError::UnsafePath(path.to_owned()));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(ManifestError::UnsafePath(path.to_owned()));
    }
    if path.len() >= 2 && path.as_bytes()[1] == b':' {
        return Err(ManifestError::UnsafePath(path.to_owned()));
    }

    let mut clean_segments = Vec::new();
    for segment in path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(ManifestError::UnsafePath(path.to_owned()));
        }
        clean_segments.push(segment);
    }

    if clean_segments.is_empty() {
        return Ok(".".to_owned());
    }
    Ok(clean_segments.join("/"))
}

/// Resolves a reference found inside a manifest located at `manifest_dir` (repo-relative, e.g.
/// `"apps/unity-2022.3.50f1"` or `""` for root).
///
/// Rules:
/// - `http://` or `https://` -> `AbsoluteUrl`
/// - leading `/` -> relative to repository root
/// - otherwise -> relative to `manifest_dir`
pub fn resolve_manifest_ref(manifest_dir: &str, reference: &str) -> Result<ResolvedTarget, ManifestError> {
    let trimmed = reference.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ManifestError::UnsafePath(reference.to_owned()));
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Ok(ResolvedTarget::AbsoluteUrl(trimmed.to_owned()));
    }

    let raw = if let Some(stripped) = trimmed.strip_prefix('/') {
        stripped.to_owned()
    } else if manifest_dir.is_empty() || manifest_dir == "." {
        trimmed.to_owned()
    } else {
        format!("{}/{trimmed}", manifest_dir.trim_end_matches(['/', '\\']))
    };

    let clean = validate_rel_path(&raw)?;
    if clean == "." {
        return Err(ManifestError::UnsafePath(reference.to_owned()));
    }
    Ok(ResolvedTarget::RepoRelative(clean))
}

/// Validates a 64-character hexadecimal SHA-256 string.
pub fn validate_sha256_hex(digest: &str) -> Result<(), ManifestError> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ManifestError::InvalidSha256(digest.to_owned()));
    }
    Ok(())
}

/// Strips surrounding whitespace and matching outer quotes (`"..."` or `'...'`) from user-entered
/// paths or URLs (e.g. Windows Explorer "Copy as path" pastes `"F:\debug\drydock-repo"`).
pub fn sanitize_user_path(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        if let Some(inner) = s.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            s = inner.trim();
        } else if let Some(inner) = s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
            s = inner.trim();
        } else {
            break;
        }
    }
    s.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_root_and_absolute_refs() {
        assert_eq!(
            resolve_manifest_ref("apps/unity-2022", "UnitySetup64.exe").unwrap(),
            ResolvedTarget::RepoRelative("apps/unity-2022/UnitySetup64.exe".to_owned())
        );
        assert_eq!(
            resolve_manifest_ref("apps/unity-2022", "/shared/unity/openjdk.zip").unwrap(),
            ResolvedTarget::RepoRelative("shared/unity/openjdk.zip".to_owned())
        );
        assert_eq!(
            resolve_manifest_ref("apps/unity-2022", "https://cdn.example.com/a.zip").unwrap(),
            ResolvedTarget::AbsoluteUrl("https://cdn.example.com/a.zip".to_owned())
        );
    }

    #[test]
    fn rejects_traversal_and_drive_paths() {
        assert!(resolve_manifest_ref("apps/a", "../secret.txt").is_err());
        assert!(validate_rel_path("C:\\Windows\\System32").is_err());
        assert!(validate_rel_path("a/../../b").is_err());
    }

    #[test]
    fn validates_app_ids() {
        assert!(validate_app_id("unity-2022.3.50f1").is_ok());
        assert!(validate_app_id("shader_checker").is_ok());
        assert!(validate_app_id("BadUpper").is_err());
        assert!(validate_app_id("../escape").is_err());
        assert!(validate_app_id("a").is_err());
    }
}
