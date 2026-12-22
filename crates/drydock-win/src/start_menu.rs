use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// An existing Windows application discovered from Start Menu `.lnk` shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartMenuApp {
    pub id: String,
    pub name: String,
    pub shortcut_path: PathBuf,
    pub folder_category: String,
}

/// Scans standard Windows Start Menu `Programs` folders (both machine-wide and per-user)
/// to index existing installed apps for the Quick Launcher.
pub fn scan_start_menu_apps() -> Vec<StartMenuApp> {
    #[cfg(windows)]
    {
        let mut roots = Vec::new();
        if let Ok(program_data) = std::env::var("ProgramData") {
            roots.push(
                PathBuf::from(program_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        if let Ok(app_data) = std::env::var("APPDATA") {
            roots.push(
                PathBuf::from(app_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        scan_start_menu_roots(&roots)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn scan_start_menu_roots(roots: &[PathBuf]) -> Vec<StartMenuApp> {
    let mut dedup: BTreeMap<String, StartMenuApp> = BTreeMap::new();
    for root in roots {
        if root.is_dir() {
            walk_start_menu_dir(root, root, 0, &mut dedup);
        }
    }
    dedup.into_values().collect()
}

fn walk_start_menu_dir(root: &Path, dir: &Path, depth: usize, out: &mut BTreeMap<String, StartMenuApp>) {
    if depth > 4 {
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
        if ft.is_dir() {
            if depth == 0
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Drydock"))
            {
                continue;
            }
            walk_start_menu_dir(root, &path, depth + 1, out);
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let is_lnk = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.trim();
        if name.is_empty() || is_noisy_shortcut(name) {
            continue;
        }

        let folder_category = path
            .parent()
            .and_then(|p| p.strip_prefix(root).ok())
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "开始菜单".to_owned());

        let key = name.to_ascii_lowercase();
        let id = format!("startmenu:{key}");
        out.insert(
            key,
            StartMenuApp {
                id,
                name: name.to_owned(),
                shortcut_path: path,
                folder_category,
            },
        );
    }
}

fn is_noisy_shortcut(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const NOISE: &[&str] = &[
        "uninstall",
        "卸载",
        "readme",
        "自述",
        "help",
        "帮助文档",
        "documentation",
        "manual",
        "license",
        "website",
        "release notes",
        "visit ",
        "check for updates",
    ];
    NOISE.iter().any(|kw| lower.contains(kw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_lnk_and_filters_uninstallers() {
        let base = std::env::temp_dir().join(format!("drydock-sm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("DevTools");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("Visual Studio Code.lnk"), b"").unwrap();
        std::fs::write(sub.join("Uninstall Code.lnk"), b"").unwrap();
        std::fs::write(base.join("微信.lnk"), b"").unwrap();

        let apps = scan_start_menu_roots(std::slice::from_ref(&base));
        assert_eq!(apps.len(), 2);
        assert!(apps.iter().any(|a| a.name == "Visual Studio Code"));
        assert!(apps.iter().any(|a| a.name == "微信"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
