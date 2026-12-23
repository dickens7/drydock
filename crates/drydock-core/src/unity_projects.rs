use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use drydock_manifest::{AppKind, DrydockConfig, LocalState, UnityProjectConfig};

use crate::paths::PathLayout;

const MAX_WORKSPACE_SCAN_DEPTH: usize = 5;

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

/// Normalizes a Unity version string by stripping optional leading `"Unity "` / `"unity-"`
/// prefixes and trailing revision suffixes like `" (d6f3d73be958)"`.
pub fn normalize_unity_version(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_rev = match trimmed.find('(') {
        Some(idx) => trimmed[..idx].trim(),
        None => trimmed,
    };
    if let Some((prefix, suffix)) = without_rev.split_at_checked(5)
        && prefix.eq_ignore_ascii_case("unity")
    {
        let rest = suffix.trim_start_matches([' ', '-', '_', ':']);
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return rest.to_owned();
        }
    }
    without_rev.to_owned()
}

/// Checks whether a normalized string looks like a Unity Editor version (`2022.3.71f1`, `6000.7.1f1`).
pub fn looks_like_unity_version(raw: &str) -> bool {
    let norm = normalize_unity_version(raw);
    !norm.is_empty()
        && !norm.to_ascii_lowercase().ends_with(".exe")
        && norm.chars().next().is_some_and(|c| c.is_ascii_digit())
        && norm.contains('.')
        && norm
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Resolves a user-supplied or registry-supplied path into an existing `Unity.exe` file.
/// Accepts:
/// - Direct executable path (`...\Editor\Unity.exe`)
/// - `Editor` directory (`...\Unity 6000.7.1f1\Editor` -> `...\Editor\Unity.exe`)
/// - Unity root directory (`...\Unity 6000.7.1f1` -> `...\Editor\Unity.exe`)
pub fn resolve_unity_exe_path(raw_path: &Path) -> Option<PathBuf> {
    if raw_path.is_file() {
        return Some(raw_path.to_path_buf());
    }
    if raw_path.is_dir() {
        let direct = raw_path.join("Unity.exe");
        if direct.is_file() {
            return Some(direct);
        }
        let nested = raw_path.join("Editor").join("Unity.exe");
        if nested.is_file() {
            return Some(nested);
        }
    }
    None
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
            let ver = normalize_unity_version(rest);
            if !ver.is_empty() {
                return Some(ver);
            }
        }
    }
    None
}

/// Returns true if `dir` looks like a Unity project directory (`ProjectSettings/ProjectVersion.txt` exists).
pub fn is_unity_project_dir(dir: &Path) -> bool {
    dir.join("ProjectSettings").join("ProjectVersion.txt").is_file()
}

/// Scans `root` (and up to `MAX_WORKSPACE_SCAN_DEPTH` levels of subdirectories) to discover
/// all Unity projects in a workspace.
pub fn scan_unity_projects_in_workspace(root: &Path) -> Vec<DiscoveredUnityProject> {
    let mut found = Vec::new();
    walk_workspace_for_unity(root, 0, &mut found);
    found.sort_by_key(|a| a.name.to_ascii_lowercase());
    found
}

fn should_skip_workspace_subdir(name_lower: &str) -> bool {
    matches!(
        name_lower,
        ".git"
            | ".svn"
            | ".hg"
            | ".vs"
            | ".idea"
            | ".vscode"
            | ".cursor"
            | "library"
            | "temp"
            | "obj"
            | "logs"
            | "packages"
            | "usersettings"
            | "node_modules"
            | "target"
            | "build"
            | "builds"
            | "$recycle.bin"
            | "system volume information"
            | "windows"
            | "appdata"
            | "programdata"
    )
}

fn build_discovered_project(dir: &Path) -> DiscoveredUnityProject {
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string());
    let detected_version = parse_unity_project_version(dir);
    DiscoveredUnityProject {
        name,
        path: dir.to_path_buf(),
        detected_version,
    }
}

fn walk_workspace_for_unity(dir: &Path, depth: usize, out: &mut Vec<DiscoveredUnityProject>) {
    if !dir.is_dir() {
        return;
    }
    if is_unity_project_dir(dir) {
        out.push(build_discovered_project(dir));
        // Do not recurse into a Unity project's Assets/Library/Packages.
        return;
    }
    if depth >= MAX_WORKSPACE_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if should_skip_workspace_subdir(&name_lower) {
            continue;
        }
        walk_workspace_for_unity(&entry.path(), depth + 1, out);
    }
}

/// Automatically discovers Unity projects already known on this machine from:
/// 1. Windows Registry `HKCU\Software\Unity Technologies\Unity Editor 5.x` (`RecentlyUsedProjectPaths-*`)
/// 2. Unity Hub `projects-v1.json` and `projectDir.json`
/// 3. FreeUnityHUB `config.json` (when present)
pub fn discover_local_unity_projects() -> Vec<DiscoveredUnityProject> {
    let mut candidate_dirs: Vec<PathBuf> = drydock_win::discover_registry_recent_unity_projects();

    if let Ok(appdata) = std::env::var("APPDATA") {
        let roaming = PathBuf::from(appdata);
        for hub_dir_name in ["UnityHub", "Unity Hub"] {
            let hub_dir = roaming.join(hub_dir_name);
            if let Ok(raw) = std::fs::read_to_string(hub_dir.join("projects-v1.json")) {
                candidate_dirs.extend(parse_unity_hub_projects_json(&raw));
            }
            if let Ok(raw) = std::fs::read_to_string(hub_dir.join("projectDir.json"))
                && let Ok(default_dir) = serde_json::from_str::<String>(&raw)
            {
                let trimmed = default_dir.trim();
                if !trimmed.is_empty() {
                    for item in scan_unity_projects_in_workspace(Path::new(trimmed)) {
                        candidate_dirs.push(item.path);
                    }
                }
            }
        }
        if let Ok(raw) = std::fs::read_to_string(roaming.join("FreeUnityHUB").join("config.json")) {
            candidate_dirs.extend(parse_unity_hub_projects_json(&raw));
        }
    }

    let mut seen_keys = BTreeSet::new();
    let mut out = Vec::new();
    for dir in candidate_dirs {
        if !is_unity_project_dir(&dir) {
            continue;
        }
        let key = normalize_project_path(&dir.to_string_lossy());
        if seen_keys.insert(key) {
            out.push(build_discovered_project(&dir));
        }
    }
    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

fn normalize_project_path(path: &str) -> String {
    path.trim()
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod path_normalization_tests {
    use super::normalize_project_path;

    #[test]
    fn normalizes_slashes_and_trailing_separators() {
        assert_eq!(
            normalize_project_path(r"D:/Unity/Projects/Game/"),
            normalize_project_path(r"d:\unity\projects\game")
        );
    }
}

/// Parses project paths from Unity Hub `projects-v1.json` (or compatible JSON structures).
pub fn parse_unity_hub_projects_json(raw: &str) -> Vec<PathBuf> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    collect_json_project_paths(&val, &mut paths);
    paths
}

fn collect_json_project_paths(val: &serde_json::Value, out: &mut Vec<PathBuf>) {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(p) = map.get("path").and_then(serde_json::Value::as_str) {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    out.push(PathBuf::from(trimmed));
                }
            }
            for child in map.values() {
                collect_json_project_paths(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_project_paths(item, out);
            }
        }
        _ => {}
    }
}

/// Discovers locally installed Unity Editors from Windows Registry (`Unity Technologies\Installer`),
/// Unity Hub `editors.json` / `secondaryInstallPath.json`, standard Hub directories, and
/// `<Drive>:\Program Files\Unity*` / `<Drive>:\Unity*` installations.
pub fn discover_unity_hub_editors() -> Vec<ResolvedUnityEditor> {
    let mut by_version: BTreeMap<String, ResolvedUnityEditor> = BTreeMap::new();

    for (subkey_name, dir) in drydock_win::discover_registry_unity_editor_dirs() {
        insert_discovered_editor(&mut by_version, &subkey_name, &dir);
    }

    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let roaming = PathBuf::from(appdata);
            for hub_dir_name in ["UnityHub", "Unity Hub"] {
                let editors_file = roaming.join(hub_dir_name).join("editors.json");
                if let Ok(raw) = std::fs::read_to_string(editors_file) {
                    for (ver, path) in parse_unity_hub_editors_json(&raw) {
                        insert_discovered_editor(&mut by_version, &ver, &path);
                    }
                }
            }
        }

        let hub_roots = collect_windows_hub_roots();
        for ed in scan_unity_editor_roots(&hub_roots) {
            by_version.entry(ed.version.clone()).or_insert(ed);
        }

        for parent in collect_windows_direct_parents() {
            scan_direct_unity_folders(&parent, &mut by_version);
        }
    }

    by_version.into_values().collect()
}

#[cfg(windows)]
fn collect_windows_hub_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(pf) = std::env::var("ProgramFiles") {
        roots.push(PathBuf::from(pf).join("Unity").join("Hub").join("Editor"));
    }
    for letter in b'C'..=b'Z' {
        let drive = format!("{}:\\", char::from(letter));
        if !Path::new(&drive).exists() {
            continue;
        }
        roots.push(PathBuf::from(format!(
            "{}:\\Program Files\\Unity\\Hub\\Editor",
            char::from(letter)
        )));
        roots.push(PathBuf::from(format!(
            "{}:\\Unity\\Hub\\Editor",
            char::from(letter)
        )));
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
                roots.push(PathBuf::from(trimmed));
            }
        }
    }
    roots
}

#[cfg(windows)]
fn collect_windows_direct_parents() -> Vec<PathBuf> {
    let mut parents = Vec::new();
    for letter in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", char::from(letter)));
        if !root.exists() {
            continue;
        }
        let pf = root.join("Program Files");
        if pf.is_dir() {
            parents.push(pf);
        }
        parents.push(root);
    }
    parents
}

#[cfg(windows)]
fn scan_direct_unity_folders(parent: &Path, by_version: &mut BTreeMap<String, ResolvedUnityEditor>) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if !fname_str.to_ascii_lowercase().starts_with("unity") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            insert_discovered_editor(by_version, &fname_str, &path);
        }
    }
}

fn insert_discovered_editor(
    by_version: &mut BTreeMap<String, ResolvedUnityEditor>,
    version_hint: &str,
    candidate_path: &Path,
) {
    let Some(exe) = resolve_unity_exe_path(candidate_path) else {
        return;
    };
    let hinted = normalize_unity_version(version_hint);
    let version = if looks_like_unity_version(&hinted) {
        hinted
    } else if let Some(guessed) = guess_unity_version_from_exe_path(&exe) {
        guessed
    } else {
        return;
    };
    by_version.entry(version.clone()).or_insert(ResolvedUnityEditor {
        version,
        exe_path: exe,
        origin: UnityEditorOrigin::UnityHub,
    });
}

/// Parses `%APPDATA%\UnityHub\editors.json` where `location` can be either a string or string array.
pub fn parse_unity_hub_editors_json(raw: &str) -> Vec<(String, PathBuf)> {
    let Ok(map) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, obj) in map {
        let ver_raw = obj
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&key);
        let ver = normalize_unity_version(ver_raw);
        let Some(loc_val) = obj.get("location") else {
            continue;
        };
        match loc_val {
            serde_json::Value::String(s) if !s.trim().is_empty() => {
                out.push((ver, PathBuf::from(s.trim())));
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str()
                        && !s.trim().is_empty()
                    {
                        out.push((ver.clone(), PathBuf::from(s.trim())));
                    }
                }
            }
            _ => {}
        }
    }
    out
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
            let raw_name = entry.file_name().to_string_lossy().into_owned();
            insert_discovered_editor(&mut by_version, &raw_name, &dir);
        }
    }
    by_version.into_values().collect()
}

/// Combines all locally available Unity Editors with deterministic precedence:
/// 1. Drydock-managed installed Unity Editors
/// 2. Manually registered external Unity Editors in `config.toml`
/// 3. Auto-discovered Unity Hub / Registry editors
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
        let version = normalize_unity_version(&entry.version);
        by_ver.insert(
            version.clone(),
            ResolvedUnityEditor {
                version,
                exe_path: exe,
                origin: UnityEditorOrigin::DrydockInstalled,
            },
        );
    }

    for ext in &config.external_unity_editors {
        let version = normalize_unity_version(&ext.version);
        if version.is_empty() {
            continue;
        }
        let raw_path = PathBuf::from(&ext.exe_path);
        let exe_path = resolve_unity_exe_path(&raw_path).unwrap_or(raw_path);
        by_ver
            .entry(version.clone())
            .or_insert_with(|| ResolvedUnityEditor {
                version,
                exe_path,
                origin: UnityEditorOrigin::ManualConfig,
            });
    }

    for hub in hub_editors {
        let version = normalize_unity_version(&hub.version);
        by_ver
            .entry(version.clone())
            .or_insert_with(|| ResolvedUnityEditor {
                version,
                exe_path: hub.exe_path.clone(),
                origin: hub.origin,
            });
    }

    let mut list: Vec<ResolvedUnityEditor> = by_ver.into_values().collect();
    list.sort_by(|a, b| b.version.cmp(&a.version));
    list
}

/// Determines the effective Unity version a project wants (`preferred_editor_version` override
/// or live-read `ProjectSettings/ProjectVersion.txt`), normalized without `"Unity "` prefix.
pub fn effective_project_version(project: &UnityProjectConfig) -> Option<String> {
    if let Some(pref) = &project.preferred_editor_version {
        let norm = normalize_unity_version(pref);
        if !norm.is_empty() {
            return Some(norm);
        }
    }
    parse_unity_project_version(Path::new(&project.path))
}

/// Attempts to guess a normalized Unity version string from a selected `Unity.exe` or editor folder path
/// such as `C:\Program Files\Unity\Hub\Editor\2022.3.50f1\Editor\Unity.exe` or
/// `E:\Program Files\Unity 6000.7.1f1\Editor\Unity.exe`.
pub fn guess_unity_version_from_exe_path(exe_path: &Path) -> Option<String> {
    for ancestor in exe_path.ancestors().take(5) {
        if let Some(name) = ancestor.file_name().and_then(|s| s.to_str()) {
            let norm = normalize_unity_version(name);
            if looks_like_unity_version(&norm) {
                return Some(norm);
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
    fn normalizes_unity_prefix_and_revision() {
        assert_eq!(normalize_unity_version("Unity 6000.7.1f1"), "6000.7.1f1");
        assert_eq!(normalize_unity_version("unity-2022.3.71f1"), "2022.3.71f1");
        assert_eq!(normalize_unity_version("6000.7.1f1 (d6f3d73be958)"), "6000.7.1f1");
    }

    #[test]
    fn scans_deep_workspace_and_skips_nested_dirs() {
        let base = std::env::temp_dir().join(format!("drydock-unity-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let p1 = base.join("GameAlpha").join("ProjectSettings");
        let p2 = base
            .join("tc-project")
            .join("projects")
            .join("tc-client")
            .join("ProjectSettings");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p1.join("ProjectVersion.txt"), "m_EditorVersion: 2022.3.50f1\n").unwrap();
        std::fs::write(p2.join("ProjectVersion.txt"), "m_EditorVersion: 6000.7.1f1\n").unwrap();

        let found = scan_unity_projects_in_workspace(&base);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "GameAlpha");
        assert_eq!(found[0].detected_version.as_deref(), Some("2022.3.50f1"));
        assert_eq!(found[1].name, "tc-client");
        assert_eq!(found[1].detected_version.as_deref(), Some("6000.7.1f1"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn guesses_unity_version_from_hub_and_prefixed_editor_paths() {
        let p1 = Path::new("C:/Program Files/Unity/Hub/Editor/2022.3.50f1/Editor/Unity.exe");
        assert_eq!(
            guess_unity_version_from_exe_path(p1).as_deref(),
            Some("2022.3.50f1")
        );

        let p2 = Path::new("E:/Program Files/Unity 6000.7.1f1/Editor/Unity.exe");
        assert_eq!(
            guess_unity_version_from_exe_path(p2).as_deref(),
            Some("6000.7.1f1")
        );

        let p3 = Path::new("E:/Program Files/Unity 6000.7.1f1/Editor");
        assert_eq!(
            guess_unity_version_from_exe_path(p3).as_deref(),
            Some("6000.7.1f1")
        );
    }

    #[test]
    fn resolves_unity_exe_from_editor_or_root_folder() {
        let root = std::env::temp_dir().join(format!("drydock-unity-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let editor_dir = root.join("Unity 6000.7.1f1").join("Editor");
        std::fs::create_dir_all(&editor_dir).unwrap();
        let exe_file = editor_dir.join("Unity.exe");
        std::fs::write(&exe_file, b"stub").unwrap();

        assert_eq!(
            resolve_unity_exe_path(&exe_file).as_deref(),
            Some(exe_file.as_path())
        );
        assert_eq!(
            resolve_unity_exe_path(&editor_dir).as_deref(),
            Some(exe_file.as_path())
        );
        assert_eq!(
            resolve_unity_exe_path(&root.join("Unity 6000.7.1f1")).as_deref(),
            Some(exe_file.as_path())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_hub_editors_json_array_and_string_locations() {
        let sample = r#"{
            "2021.3.20f1": {
                "version": "2021.3.20f1",
                "location": ["E:\\Program Files\\Unity 2021.3.20f1\\Editor\\Unity.exe"],
                "manual": true
            },
            "6000.7.1f1": {
                "version": "Unity 6000.7.1f1",
                "location": "E:\\Program Files\\Unity 6000.7.1f1\\Editor\\Unity.exe"
            }
        }"#;
        let parsed = parse_unity_hub_editors_json(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "2021.3.20f1");
        assert_eq!(parsed[1].0, "6000.7.1f1");
    }

    #[test]
    fn parses_hub_projects_v1_json() {
        let sample = r#"{
            "schema_version": "v1",
            "data": {
                "tc": { "title": "tc-client", "path": "D:\\develop\\tc-project\\projects\\tc-client" }
            }
        }"#;
        let paths = parse_unity_hub_projects_json(sample);
        assert_eq!(
            paths,
            vec![PathBuf::from(r"D:\develop\tc-project\projects\tc-client")]
        );
    }

    #[test]
    fn heals_legacy_folder_exe_path_and_prefixed_version_matching() {
        let root = std::env::temp_dir().join(format!("drydock-unity-heal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let editor_dir = root.join("Unity 6000.7.1f1").join("Editor");
        std::fs::create_dir_all(&editor_dir).unwrap();
        let exe_file = editor_dir.join("Unity.exe");
        std::fs::write(&exe_file, b"stub").unwrap();

        let proj_dir = root.join("tc-client");
        std::fs::create_dir_all(proj_dir.join("ProjectSettings")).unwrap();
        std::fs::write(
            proj_dir.join("ProjectSettings").join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.7.1f1\n",
        )
        .unwrap();

        let mut cfg = DrydockConfig::default();
        cfg.external_unity_editors
            .push(drydock_manifest::ExternalUnityEditor {
                version: "Unity 6000.7.1f1".to_owned(),
                exe_path: editor_dir.display().to_string(),
            });

        let layout = PathLayout::portable(root.join("data-root"));
        let editors = collect_all_local_unity_editors(&cfg, &LocalState::default(), &layout, &[]);
        assert_eq!(editors.len(), 1);
        assert_eq!(editors[0].version, "6000.7.1f1");
        assert_eq!(editors[0].exe_path, exe_file);

        let auto_proj = UnityProjectConfig {
            id: "p1".to_owned(),
            name: "tc-client".to_owned(),
            path: proj_dir.display().to_string(),
            preferred_editor_version: None,
            extra_args: vec![],
            notes: String::new(),
            tags: vec![],
        };
        assert_eq!(
            effective_project_version(&auto_proj).as_deref(),
            Some("6000.7.1f1")
        );

        let mut overridden_proj = auto_proj;
        overridden_proj.preferred_editor_version = Some("Unity 6000.7.1f1".to_owned());
        assert_eq!(
            effective_project_version(&overridden_proj).as_deref(),
            Some("6000.7.1f1")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_discovery_smoke_does_not_fail() {
        let editors = discover_unity_hub_editors();
        for ed in &editors {
            println!("DISCOVERED_EDITOR: {} -> {}", ed.version, ed.exe_path.display());
            assert!(ed.exe_path.is_file());
        }
        let projects = discover_local_unity_projects();
        for p in &projects {
            println!(
                "DISCOVERED_PROJECT: {} ({:?}) -> {}",
                p.name,
                p.detected_version,
                p.path.display()
            );
            assert!(is_unity_project_dir(&p.path));
        }
    }
}
