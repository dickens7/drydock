use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use drydock_manifest::{AppKind, DrydockConfig, LocalState, UnityProjectConfig};

use crate::paths::PathLayout;

/// Where a locally available Unity Editor binary was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnityEditorOrigin {
    DrydockInstalled,
    ManualConfig,
    UnityHub,
}

/// A locally available Unity Editor installation ready to open projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedUnityEditor {
    pub version: String,
    pub exe_path: PathBuf,
    pub origin: UnityEditorOrigin,
}

/// Result of inspecting a Unity project folder on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredUnityProject {
    pub name: String,
    pub path: PathBuf,
    pub detected_version: Option<String>,
}

/// Parses `ProjectSettings/ProjectVersion.txt` inside a Unity project directory
/// and extracts `m_EditorVersion` (e.g. `2022.3.50f1`, `6000.0.23f1`).
pub fn parse_unity_project_version(project_dir: &Path) -> Option<String> {
    let version_file = project_dir.join("ProjectSettings").join("ProjectVersion.txt");
    let text = std::fs::read_to_string(version_file).ok()?;
    parse_project_version_text(&text)
}

pub fn parse_project_version_text(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("m_EditorVersion:") {
            let ver = rest.trim();
            if !ver.is_empty() {
                return Some(ver.to_owned());
            }
        }
    }
    None
}

/// Returns true if `dir` looks like a Unity project directory (`ProjectSettings/ProjectVersion.txt` exists).
pub fn is_unity_project_dir(dir: &Path) -> bool {
    dir.join("ProjectSettings").join("ProjectVersion.txt").is_file()
}

/// Scans `root` (and up to 2 levels of subdirectories) to discover all Unity projects in a workspace.
pub fn scan_unity_projects_in_workspace(root: &Path) -> Vec<DiscoveredUnityProject> {
    let mut found = Vec::new();
    walk_workspace_for_unity(root, 0, &mut found);
    found.sort_by_key(|a| a.name.to_ascii_lowercase());
    found
}

fn walk_workspace_for_unity(dir: &Path, depth: usize, out: &mut Vec<DiscoveredUnityProject>) {
    if !dir.is_dir() {
        return;
    }
    if is_unity_project_dir(dir) {
        let name = dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.display().to_string());
        let detected_version = parse_unity_project_version(dir);
        out.push(DiscoveredUnityProject {
            name,
            path: dir.to_path_buf(),
            detected_version,
        });
        // Do not recurse into a Unity project's Assets/Library/Packages.
        return;
    }
    if depth >= 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let fname = entry.file_name();
        let name_lower = fname.to_string_lossy().to_ascii_lowercase();
        if matches!(
            name_lower.as_str(),
            ".git"
                | ".vs"
                | ".idea"
                | "library"
                | "temp"
                | "obj"
                | "logs"
                | "packages"
                | "node_modules"
                | "target"
        ) {
            continue;
        }
        walk_workspace_for_unity(&path, depth + 1, out);
    }
}

/// Discovers locally installed Unity Editors from Unity Hub standard paths (and Unity Hub's
/// `secondaryInstallPath.json` on Windows), returning `(version, Editor/Unity.exe)` entries.
pub fn discover_unity_hub_editors() -> Vec<ResolvedUnityEditor> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut search_roots: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            search_roots.push(PathBuf::from(pf).join("Unity").join("Hub").join("Editor"));
        }
        for drive in ["C:", "D:", "E:", "F:"] {
            search_roots.push(PathBuf::from(format!(
                "{drive}\\Program Files\\Unity\\Hub\\Editor"
            )));
            search_roots.push(PathBuf::from(format!("{drive}\\Unity\\Hub\\Editor")));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let secondary_file = PathBuf::from(appdata)
                .join("UnityHub")
                .join("secondaryInstallPath.json");
            if let Ok(raw) = std::fs::read_to_string(secondary_file)
                && let Ok(parsed) = serde_json::from_str::<String>(&raw)
            {
                let trimmed = parsed.trim();
                if !trimmed.is_empty() {
                    search_roots.push(PathBuf::from(trimmed));
                }
            }
        }
    }

    scan_unity_editor_roots(&search_roots)
}

pub fn scan_unity_editor_roots(roots: &[PathBuf]) -> Vec<ResolvedUnityEditor> {
    let mut by_version: BTreeMap<String, ResolvedUnityEditor> = BTreeMap::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let version = entry.file_name().to_string_lossy().trim().to_owned();
            if version.is_empty() {
                continue;
            }
            let exe = dir.join("Editor").join("Unity.exe");
            if exe.is_file() {
                by_version.entry(version.clone()).or_insert(ResolvedUnityEditor {
                    version,
                    exe_path: exe,
                    origin: UnityEditorOrigin::UnityHub,
                });
            }
        }
    }
    by_version.into_values().collect()
}

/// Combines all locally available Unity Editors with deterministic precedence:
/// 1. Drydock-managed installed Unity Editors
/// 2. Manually registered external Unity Editors in `config.toml`
/// 3. Auto-discovered Unity Hub editors
pub fn collect_all_local_unity_editors(
    config: &DrydockConfig,
    state: &LocalState,
    layout: &PathLayout,
    hub_editors: &[ResolvedUnityEditor],
) -> Vec<ResolvedUnityEditor> {
    let mut by_ver: BTreeMap<String, ResolvedUnityEditor> = BTreeMap::new();

    for entry in state.installed.values() {
        if entry.kind != AppKind::UnityEditor {
            continue;
        }
        let dir = layout.resolve_stored_path(&entry.install_dir);
        let rel = entry.entrypoint_rel.as_deref().unwrap_or("Editor/Unity.exe");
        let exe = dir.join(rel);
        by_ver.insert(
            entry.version.clone(),
            ResolvedUnityEditor {
                version: entry.version.clone(),
                exe_path: exe,
                origin: UnityEditorOrigin::DrydockInstalled,
            },
        );
    }

    for ext in &config.external_unity_editors {
        by_ver
            .entry(ext.version.clone())
            .or_insert_with(|| ResolvedUnityEditor {
                version: ext.version.clone(),
                exe_path: PathBuf::from(&ext.exe_path),
                origin: UnityEditorOrigin::ManualConfig,
            });
    }

    for hub in hub_editors {
        by_ver.entry(hub.version.clone()).or_insert_with(|| hub.clone());
    }

    let mut list: Vec<ResolvedUnityEditor> = by_ver.into_values().collect();
    list.sort_by(|a, b| b.version.cmp(&a.version));
    list
}

/// Determines the effective Unity version a project wants (`preferred_editor_version` override
/// or live-read `ProjectSettings/ProjectVersion.txt`).
pub fn effective_project_version(project: &UnityProjectConfig) -> Option<String> {
    if let Some(pref) = &project.preferred_editor_version {
        let trimmed = pref.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    parse_unity_project_version(Path::new(&project.path))
}

/// Attempts to guess a Unity version string from a selected `Unity.exe` path such as
/// `C:\Program Files\Unity\Hub\Editor\2022.3.50f1\Editor\Unity.exe`.
pub fn guess_unity_version_from_exe_path(exe_path: &Path) -> Option<String> {
    for ancestor in exe_path.ancestors().skip(1).take(3) {
        if let Some(name) = ancestor.file_name().and_then(|s| s.to_str()) {
            let trimmed = name.trim();
            if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) && trimmed.contains('.') {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_project_version_txt() {
        let sample = "\
m_EditorVersion: 2022.3.50f1
m_EditorVersionWithRevision: 2022.3.50f1 (c91f43a51234)
";
        assert_eq!(parse_project_version_text(sample).as_deref(), Some("2022.3.50f1"));
    }

    #[test]
    fn scans_workspace_and_skips_nested_dirs() {
        let base = std::env::temp_dir().join(format!("drydock-unity-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let p1 = base.join("GameAlpha").join("ProjectSettings");
        let p2 = base.join("Team").join("VRDemo").join("ProjectSettings");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p1.join("ProjectVersion.txt"), "m_EditorVersion: 2022.3.50f1\n").unwrap();
        std::fs::write(p2.join("ProjectVersion.txt"), "m_EditorVersion: 6000.0.23f1\n").unwrap();

        let found = scan_unity_projects_in_workspace(&base);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "GameAlpha");
        assert_eq!(found[0].detected_version.as_deref(), Some("2022.3.50f1"));
        assert_eq!(found[1].name, "VRDemo");
        assert_eq!(found[1].detected_version.as_deref(), Some("6000.0.23f1"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn guesses_unity_version_from_editor_path() {
        let p = Path::new("C:/Program Files/Unity/Hub/Editor/2022.3.50f1/Editor/Unity.exe");
        assert_eq!(
            guess_unity_version_from_exe_path(p).as_deref(),
            Some("2022.3.50f1")
        );
    }
}
