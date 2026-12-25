//! Pure workflow rules shared by the desktop views. No filesystem or UI access.

use std::collections::{BTreeMap, BTreeSet};

use drydock_manifest::UnityModule;
use semver::Version;

use crate::TaskPhase;

/// Only advertise an upgrade when the ordering is known. Build metadata and
/// arbitrary release labels must not turn an equal/older release into an upgrade.
pub fn is_newer_version(installed: &str, available: &str) -> bool {
    let installed = installed.trim().trim_start_matches(['v', 'V']);
    let available = available.trim().trim_start_matches(['v', 'V']);
    if let (Ok(current), Ok(candidate)) = (Version::parse(installed), Version::parse(available)) {
        return candidate.cmp_precedence(&current).is_gt();
    }
    match (unity_version_key(installed), unity_version_key(available)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

fn unity_version_key(value: &str) -> Option<(u64, u64, u64, u8, u64)> {
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let release = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let split = release.find(|c: char| !c.is_ascii_digit())?;
    let patch = release.get(..split)?.parse().ok()?;
    let channel = match release.as_bytes().get(split)? {
        b'a' => 0,
        b'b' => 1,
        b'f' => 2,
        b'p' => 3,
        _ => return None,
    };
    let revision = release.get(split + 1..)?.parse().ok()?;
    Some((major, minor, patch, channel, revision))
}

/// None means that a determinate percentage would be misleading. A downloaded
/// package is not an installed application, so later installation phases stay
/// indeterminate until the engine confirms completion.
pub fn task_progress(phase: TaskPhase, downloaded: u64, total: Option<u64>) -> Option<f32> {
    match phase {
        TaskPhase::Completed => Some(100.0),
        TaskPhase::Downloading => total
            .filter(|total| *total > 0)
            .map(|total| ((downloaded.min(total) as f64 / total as f64) * 100.0) as f32),
        _ => None,
    }
}

/// Select a module with all transitive dependencies. Removing a dependency also
/// removes its dependents, so the UI can never submit a visibly inconsistent set.
pub fn set_unity_module_selected(
    modules: &[UnityModule],
    selected: &mut BTreeSet<String>,
    id: &str,
    checked: bool,
) {
    let edges: BTreeMap<&str, Vec<&str>> = modules
        .iter()
        .map(|module| {
            (
                module.id.as_str(),
                module.depends_on.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    update_module_selection(&edges, selected, id, checked);
}

fn update_module_selection(
    edges: &BTreeMap<&str, Vec<&str>>,
    selected: &mut BTreeSet<String>,
    id: &str,
    checked: bool,
) {
    if !edges.contains_key(id) {
        return;
    }
    if checked {
        let mut pending = vec![id];
        let mut visited = BTreeSet::new();
        while let Some(next) = pending.pop() {
            if !visited.insert(next) {
                continue;
            }
            if let Some(dependencies) = edges.get(next) {
                selected.insert(next.to_owned());
                pending.extend(dependencies.iter().copied());
            }
        }
    } else {
        let mut removed = BTreeSet::from([id.to_owned()]);
        loop {
            let dependents: Vec<String> = selected
                .iter()
                .filter(|key| !removed.contains(*key))
                .filter(|key| {
                    edges
                        .get(key.as_str())
                        .is_some_and(|deps| deps.iter().any(|dependency| removed.contains(*dependency)))
                })
                .cloned()
                .collect();
            if dependents.is_empty() {
                break;
            }
            removed.extend(dependents);
        }
        selected.retain(|key| !removed.contains(key));
    }
}

#[cfg(test)]
mod tests {
    use super::{is_newer_version, task_progress, update_module_selection};
    use crate::TaskPhase;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn version_order_is_numeric_and_never_downgrades() {
        assert!(is_newer_version("1.9.0", "1.10.0"));
        assert!(!is_newer_version("2.0.0", "1.10.0"));
        assert!(!is_newer_version("1.2.0", "1.2.0"));
        assert!(is_newer_version(" v1.0.0 ", "v1.1.0"));
    }

    #[test]
    fn semver_build_metadata_is_not_an_update() {
        assert!(!is_newer_version("1.0.0+abc", "1.0.0+xyz"));
        assert!(!is_newer_version("1.0.0", "1.0.0-beta.1"));
        assert!(is_newer_version("1.0.0-beta.2", "1.0.0"));
    }

    #[test]
    fn unity_versions_respect_patch_channel_and_revision() {
        assert!(is_newer_version("2022.3.9f1", "2022.3.10f1"));
        assert!(is_newer_version("6000.0.1b8", "6000.0.1f1"));
        assert!(is_newer_version("2022.3.10f1", "2022.3.10p1"));
        assert!(!is_newer_version("2022.3.10f2", "2022.3.10f1"));
        assert!(!is_newer_version("2022.3.10f1", "2022.3.9f9"));
    }

    #[test]
    fn unknown_or_malformed_versions_are_not_guessed() {
        for candidate in [
            "",
            "latest",
            "nightly",
            "2022.3.9x1",
            "2022.3.9f",
            "2022.3.9f1.extra",
        ] {
            assert!(!is_newer_version("2022.3.8f1", candidate));
        }
        assert!(!is_newer_version("nightly", "stable"));
    }

    #[test]
    fn progress_is_bounded_and_completion_is_authoritative() {
        assert_eq!(task_progress(TaskPhase::Downloading, 120, Some(100)), Some(100.0));
        assert_eq!(task_progress(TaskPhase::Downloading, 25, Some(100)), Some(25.0));
        assert_eq!(task_progress(TaskPhase::Completed, 0, Some(100)), Some(100.0));
        assert_eq!(task_progress(TaskPhase::Downloading, 20, None), None);
        assert_eq!(task_progress(TaskPhase::Downloading, 20, Some(0)), None);
        assert_eq!(task_progress(TaskPhase::Extracting, 100, Some(100)), None);
    }

    #[test]
    fn module_selection_closes_transitive_dependencies() {
        let edges = BTreeMap::from([
            ("sdk", vec!["android"]),
            ("android", vec!["jdk"]),
            ("jdk", vec![]),
        ]);
        let mut selected = BTreeSet::new();
        update_module_selection(&edges, &mut selected, "sdk", true);
        assert_eq!(
            selected,
            BTreeSet::from(["sdk".into(), "android".into(), "jdk".into()])
        );
        update_module_selection(&edges, &mut selected, "jdk", false);
        assert!(selected.is_empty());
    }

    #[test]
    fn unrelated_modules_are_preserved_and_cycles_terminate() {
        let edges = BTreeMap::from([("a", vec!["b"]), ("b", vec!["a"]), ("webgl", vec![])]);
        let mut selected = BTreeSet::from(["webgl".into()]);
        update_module_selection(&edges, &mut selected, "a", true);
        assert_eq!(selected.len(), 3);
        update_module_selection(&edges, &mut selected, "b", false);
        assert_eq!(selected, BTreeSet::from(["webgl".into()]));
        update_module_selection(&edges, &mut selected, "unknown", true);
        assert_eq!(selected.len(), 1);
    }
}
