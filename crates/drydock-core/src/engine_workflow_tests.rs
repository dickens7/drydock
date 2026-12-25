use std::collections::BTreeMap;

use chrono::Utc;
use drydock_manifest::{AppKind, InstalledEntry, StoredPath};
use tempfile::TempDir;

use super::{Engine, InstallPhase, InstallRequest, PathLayout, TaskInfo, TaskPhase};

fn task(id: &str, phase: TaskPhase) -> TaskInfo {
    TaskInfo {
        id: id.into(),
        app_id: "fixture-app".into(),
        title: "Fixture".into(),
        phase,
        downloaded_bytes: 0,
        total_bytes: None,
        error: (phase == TaskPhase::Failed).then(|| "diagnostic to preserve".into()),
        install_request: Some(InstallRequest {
            app_id: "fixture-app".into(),
            custom_target_dir: None,
            unity_modules: vec!["android".into()],
        }),
    }
}

#[tokio::test]
async fn clearing_successes_retains_failures_cancellations_and_active_tasks() {
    let root = TempDir::new().unwrap();
    let engine = Engine::open(PathLayout::portable(root.path().to_owned())).unwrap();
    *engine.tasks.lock().unwrap() = vec![
        task("success", TaskPhase::Completed),
        task("failure", TaskPhase::Failed),
        task("cancelled", TaskPhase::Cancelled),
        task("active", TaskPhase::Downloading),
    ];
    engine.clear_completed_tasks().await;
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.tasks.len(), 3);
    assert_eq!(snapshot.tasks[0].error.as_deref(), Some("diagnostic to preserve"));
    assert_eq!(
        snapshot.tasks[0].install_request.as_ref().unwrap().unity_modules,
        ["android"]
    );
    engine.remove_task("active").await;
    assert_eq!(engine.snapshot().tasks.len(), 3);
}

#[tokio::test]
async fn completed_tasks_are_not_overwritten_by_late_progress() {
    let root = TempDir::new().unwrap();
    let engine = Engine::open(PathLayout::portable(root.path().to_owned())).unwrap();
    engine
        .tasks
        .lock()
        .unwrap()
        .push(task("done", TaskPhase::Completed));
    engine.apply_task_phase_sync("done", InstallPhase::Queued);
    assert_eq!(engine.tasks.lock().unwrap()[0].phase, TaskPhase::Completed);
}

#[tokio::test]
async fn persistence_error_finishes_task_without_publishing_unsaved_state() {
    let root = TempDir::new().unwrap();
    let layout = PathLayout::portable(root.path().to_owned());
    let engine = Engine::open(layout.clone()).unwrap();
    // A directory at the state-file path deterministically fails atomic replacement.
    // This is a fresh isolated temporary root, never the user's data directory.
    std::fs::create_dir(layout.state_file()).unwrap();
    engine
        .tasks
        .lock()
        .unwrap()
        .push(task("save-failure", TaskPhase::Finalizing));
    let entry = InstalledEntry {
        kind: AppKind::Portable,
        version: "1.0.0".into(),
        install_dir: StoredPath::RelativeToRoot {
            path: "apps/fixture-app".into(),
        },
        entrypoint_rel: None,
        installed_at: Utc::now(),
        source_id: None,
        modules: BTreeMap::new(),
    };
    let result = engine
        .finalize_install_result("save-failure", "fixture-app", Ok(entry))
        .await;
    assert!(result.is_err());
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.tasks[0].phase, TaskPhase::Failed);
    assert!(snapshot.tasks[0].error.is_some());
    assert!(snapshot.tasks[0].install_request.is_some());
    assert!(!snapshot.state.installed.contains_key("fixture-app"));
}

#[tokio::test]
async fn presentation_preferences_preserve_connected_repository_health() {
    use drydock_manifest::{BUILTIN_REPOSITORY_ID, Catalog, DrydockConfig, SourceConfig, SourceKind};
    use drydock_transport::SourceHealth;
    let root = TempDir::new().unwrap();
    let repo = root.path().join("repository");
    std::fs::create_dir(&repo).unwrap();
    let catalog = Catalog {
        schema_version: 1,
        repo_name: "Layout fixture".into(),
        generated_at: Utc::now(),
        launcher: None,
        apps: vec![],
        github_apps: vec![],
        github_categories: vec![],
        github_teams: vec![],
    };
    std::fs::write(repo.join("catalog.json"), serde_json::to_vec(&catalog).unwrap()).unwrap();
    let layout = PathLayout::portable(root.path().join("client"));
    layout.ensure_dirs().unwrap();
    let mut config = DrydockConfig {
        sources: vec![SourceConfig {
            id: BUILTIN_REPOSITORY_ID.into(),
            name: "Layout fixture".into(),
            kind: SourceKind::Local,
            url: repo.display().to_string(),
            priority: 1,
            enabled: true,
        }],
        ..DrydockConfig::default()
    };
    config.update.auto_check = false;
    crate::state_store::save_config(&layout, &config).unwrap();
    let engine = Engine::open(layout.clone()).unwrap();
    engine.refresh_catalog().await.unwrap();
    assert!(matches!(
        engine.snapshot().sources[0].health,
        SourceHealth::Connected
    ));
    let mut ui = engine.snapshot().config.ui;
    ui.app_grid = false;
    engine.update_ui_config(ui).await.unwrap();
    assert!(matches!(
        engine.snapshot().sources[0].health,
        SourceHealth::Connected
    ));
    assert!(!crate::state_store::load_config(&layout).unwrap().ui.app_grid);
}
