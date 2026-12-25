#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod archive;
pub mod archive_layout;
pub mod engine;
pub mod error;
pub mod github;
pub mod installer;
pub mod packager;
pub mod paths;
pub mod pool;
pub mod relocate;
pub mod search;
pub mod state_store;
pub mod unity_projects;
pub mod updater;
pub mod workflow;

pub use workflow::{is_newer_version, set_unity_module_selected, task_progress};

pub use archive::{compute_file_sha256, extract_archive, verify_file_sha256};
pub use engine::{
    CatalogAppEntry, Engine, EngineSnapshot, InstallRequest, TaskInfo, TaskPhase, build_quick_launch_items,
    build_recent_menu_items,
};
pub use error::CoreError;
pub use installer::{InstallPhase, is_detect_rule_satisfied};
pub use paths::{PathLayout, RunMode};
pub use pool::{DownloadPool, InstallQueue};
pub use relocate::relocate_installed_app;
pub use search::{
    PinyinKeys, QuickLaunchItem, QuickLaunchKind, matches_pinyin_query, search_quick_launch, to_pinyin_forms,
};
pub use unity_projects::{
    DiscoveredUnityProject, ResolvedUnityEditor, UnityEditorOrigin, collect_all_local_unity_editors,
    discover_local_unity_projects, discover_unity_hub_editors, effective_project_version,
    guess_unity_version_from_exe_path, is_unity_project_dir, looks_like_unity_version,
    normalize_unity_version, parse_unity_hub_editors_json, parse_unity_hub_projects_json,
    parse_unity_project_version, resolve_unity_exe_path, scan_unity_projects_in_workspace,
};
pub use updater::{EMBEDDED_UPDATE_PUBLIC_KEY, UpdateAvailable};

#[cfg(test)]
mod unity_selection_tests;

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;
    use drydock_manifest::{
        AppKind, AppManifest, Artifact, ArtifactFormat, Catalog, CatalogAppSummary, PortableManifest,
        PortableRelease, SourceConfig, SourceKind, sha256_hex,
    };
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn end_to_end_raw_exe_install_upgrade_preserving_config_and_relocate() {
        let repo = TempDir::new().unwrap();
        let portable_root = TempDir::new().unwrap();
        let relocated_root = TempDir::new().unwrap();

        let v1_bytes = b"#!/bin/sh\necho v1\n";
        let v1_sha = sha256_hex(v1_bytes);
        let app_dir = repo.path().join("apps/shader-checker");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(app_dir.join("shader-checker-1.0.0.exe"), v1_bytes).unwrap();

        let make_manifest = |ver: &str, file: &str, bytes: &[u8], sha: &str| {
            AppManifest::Portable(PortableManifest {
                schema_version: 1,
                id: "shader-checker".to_owned(),
                name: "Shader Checker".to_owned(),
                default_subdir: "Tools/shader-checker".to_owned(),
                allow_custom_dir: true,
                entrypoint: "ShaderChecker.exe".to_owned(),
                default_args: vec![],
                env: Default::default(),
                keep_paths: vec![],
                category: Some("Tools".to_owned()),
                summary: Some("Shader analysis tool".to_owned()),
                tags: vec!["shader".to_owned()],
                create_desktop_shortcut: false,
                create_start_menu_shortcut: false,
                releases: vec![PortableRelease {
                    version: ver.to_owned(),
                    published_at: Utc::now(),
                    release_notes: String::new(),
                    artifact: Artifact {
                        url: file.to_owned(),
                        format: ArtifactFormat::RawExe,
                        size: bytes.len() as u64,
                        uncompressed_size: None,
                        sha256: sha.to_owned(),
                    },
                    strip_components: 0,
                }],
            })
        };

        let m1 = make_manifest("1.0.0", "shader-checker-1.0.0.exe", v1_bytes, &v1_sha);
        fs::write(
            app_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&m1).unwrap(),
        )
        .unwrap();

        let catalog = Catalog {
            schema_version: 1,
            repo_name: "Test Repo".to_owned(),
            generated_at: Utc::now(),
            launcher: None,
            github_apps: vec![],
            github_categories: vec![],
            github_teams: vec![],
            apps: vec![CatalogAppSummary {
                id: "shader-checker".to_owned(),
                name: "Shader Checker".to_owned(),
                kind: AppKind::Portable,
                category: "Tools".to_owned(),
                latest_version: "1.0.0".to_owned(),
                summary: "Standalone tool".to_owned(),
                icon: None,
                manifest: "apps/shader-checker/manifest.json".to_owned(),
                manifest_sha256: None,
                tags: vec![],
            }],
        };
        fs::write(
            repo.path().join("catalog.json"),
            serde_json::to_vec_pretty(&catalog).unwrap(),
        )
        .unwrap();

        let layout = PathLayout::portable(portable_root.path().to_path_buf());
        let engine = Engine::open(layout).unwrap();
        engine
            .add_or_update_source(SourceConfig {
                id: "local".to_owned(),
                name: "Local Test".to_owned(),
                kind: SourceKind::Local,
                url: repo.path().display().to_string(),
                priority: 1,
                enabled: true,
            })
            .await
            .unwrap();

        engine.refresh_catalog().await.unwrap();
        engine
            .install_app(InstallRequest {
                app_id: "shader-checker".to_owned(),
                custom_target_dir: None,
                unity_modules: vec![],
            })
            .await
            .unwrap();

        let installed_dir = portable_root.path().join("apps/Tools/shader-checker");
        assert_eq!(
            fs::read(installed_dir.join("ShaderChecker.exe")).unwrap(),
            v1_bytes
        );

        // User creates a sibling config file beside the standalone exe.
        fs::write(installed_dir.join("user-config.ini"), b"theme=dark").unwrap();

        // Publish v2.0.0 and upgrade; sibling config MUST stay intact.
        let v2_bytes = b"#!/bin/sh\necho v2\n";
        let v2_sha = sha256_hex(v2_bytes);
        fs::write(app_dir.join("shader-checker-2.0.0.exe"), v2_bytes).unwrap();
        let m2 = make_manifest("2.0.0", "shader-checker-2.0.0.exe", v2_bytes, &v2_sha);
        fs::write(
            app_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&m2).unwrap(),
        )
        .unwrap();

        engine.refresh_catalog().await.unwrap();
        engine
            .install_app(InstallRequest {
                app_id: "shader-checker".to_owned(),
                custom_target_dir: None,
                unity_modules: vec![],
            })
            .await
            .unwrap();

        assert_eq!(
            fs::read(installed_dir.join("ShaderChecker.exe")).unwrap(),
            v2_bytes
        );
        assert_eq!(
            fs::read(installed_dir.join("user-config.ini")).unwrap(),
            b"theme=dark"
        );

        // Test Copy-First relocation to a custom directory outside portable root.
        let new_loc = relocated_root.path().join("MovedShaderChecker");
        engine.relocate_app("shader-checker", &new_loc).await.unwrap();
        assert_eq!(fs::read(new_loc.join("ShaderChecker.exe")).unwrap(), v2_bytes);
        assert_eq!(fs::read(new_loc.join("user-config.ini")).unwrap(), b"theme=dark");
        assert!(!installed_dir.exists());

        engine
            .install_app(InstallRequest {
                app_id: "shader-checker".to_owned(),
                custom_target_dir: None,
                unity_modules: vec![],
            })
            .await
            .unwrap();
        assert!(!installed_dir.exists());
        assert_eq!(fs::read(new_loc.join("ShaderChecker.exe")).unwrap(), v2_bytes);
        assert_eq!(
            engine
                .layout()
                .resolve_stored_path(&engine.snapshot().state.installed["shader-checker"].install_dir),
            new_loc
        );
    }

    #[tokio::test]
    async fn builtin_repository_is_added_to_legacy_config_and_keeps_disabled_state() {
        let root = TempDir::new().unwrap();
        let layout = PathLayout::portable(root.path().to_owned());
        layout.ensure_dirs().unwrap();
        let mut config = drydock_manifest::DrydockConfig::default();
        config.sources.clear();
        state_store::save_config(&layout, &config).unwrap();

        let engine = Engine::open(layout.clone()).unwrap();
        let builtin = &engine.snapshot().config.sources[0];
        assert_eq!(builtin.id, drydock_manifest::BUILTIN_REPOSITORY_ID);
        assert_eq!(builtin.url, drydock_manifest::BUILTIN_REPOSITORY_URL);
        assert!(builtin.enabled);
        engine
            .remove_source(drydock_manifest::BUILTIN_REPOSITORY_ID)
            .await
            .unwrap();
        drop(engine);

        let reopened = Engine::open(layout).unwrap();
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.config.sources.len(), 1);
        assert!(!snapshot.config.sources[0].enabled);
    }

    #[tokio::test]
    async fn repository_migration_uses_installed_version_entrypoint_and_configured_source() {
        let root = TempDir::new().unwrap();
        let input_repo = TempDir::new().unwrap();
        let target_repo = TempDir::new().unwrap();
        let app_id = "migration-test";
        let input_app_dir = input_repo.path().join("apps").join(app_id);
        fs::create_dir_all(&input_app_dir).unwrap();
        let catalog_exe = b"new catalog application";
        fs::write(input_app_dir.join("New.exe"), catalog_exe).unwrap();
        let manifest = AppManifest::Portable(PortableManifest {
            schema_version: 1,
            id: app_id.to_owned(),
            name: "Migration Test".to_owned(),
            default_subdir: "Tools/migration-test".to_owned(),
            allow_custom_dir: true,
            entrypoint: "New.exe".to_owned(),
            default_args: vec![],
            env: Default::default(),
            keep_paths: vec![],
            category: None,
            summary: None,
            tags: vec![],
            create_desktop_shortcut: false,
            create_start_menu_shortcut: false,
            releases: vec![PortableRelease {
                version: "2.0.0".to_owned(),
                published_at: Utc::now(),
                release_notes: String::new(),
                artifact: Artifact {
                    url: "New.exe".to_owned(),
                    format: ArtifactFormat::RawExe,
                    size: catalog_exe.len() as u64,
                    uncompressed_size: None,
                    sha256: sha256_hex(catalog_exe),
                },
                strip_components: 0,
            }],
        });
        fs::write(
            input_app_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        packager::build_catalog(input_repo.path(), "Input Repository", None).unwrap();

        let layout = PathLayout::portable(root.path().to_owned());
        layout.ensure_dirs().unwrap();
        let installed_dir = root.path().join("apps/Tools/migration-test");
        fs::create_dir_all(&installed_dir).unwrap();
        let installed_exe = b"installed application v1";
        fs::write(installed_dir.join("Old.exe"), installed_exe).unwrap();
        let mut state = drydock_manifest::LocalState::default();
        state.installed.insert(
            app_id.to_owned(),
            drydock_manifest::InstalledEntry {
                kind: AppKind::Portable,
                version: "1.0.0".to_owned(),
                install_dir: layout.to_stored_path(&installed_dir),
                entrypoint_rel: Some("Old.exe".to_owned()),
                installed_at: Utc::now(),
                source_id: Some("local-input".to_owned()),
                modules: Default::default(),
            },
        );
        state_store::save_state(&layout, &state).unwrap();
        let config = drydock_manifest::DrydockConfig {
            sources: vec![
                SourceConfig {
                    id: "local-input".to_owned(),
                    name: "Input Repository".to_owned(),
                    kind: SourceKind::Local,
                    url: input_repo.path().display().to_string(),
                    priority: 1,
                    enabled: true,
                },
                SourceConfig {
                    id: drydock_manifest::BUILTIN_REPOSITORY_ID.to_owned(),
                    name: "Target Repository".to_owned(),
                    kind: SourceKind::Local,
                    url: target_repo.path().display().to_string(),
                    priority: 5,
                    enabled: false,
                },
            ],
            ..Default::default()
        };
        state_store::save_config(&layout, &config).unwrap();

        let engine = Engine::open(layout).unwrap();
        engine.refresh_catalog().await.unwrap();
        assert_eq!(engine.snapshot().manifests[app_id].latest_version(), "2.0.0");
        let error = engine.pack_installed_app_to_repository(app_id).await.unwrap_err();
        assert!(error.to_string().contains("启用"));
        assert!(!target_repo.path().join("apps").exists());

        engine
            .set_source_enabled(drydock_manifest::BUILTIN_REPOSITORY_ID, true)
            .await
            .unwrap();
        let manifest_path = engine.pack_installed_app_to_repository(app_id).await.unwrap();
        assert_eq!(
            manifest_path,
            target_repo.path().join("apps").join(app_id).join("manifest.json")
        );
        let AppManifest::Portable(published) =
            AppManifest::from_json_bytes(&fs::read(&manifest_path).unwrap()).unwrap()
        else {
            panic!("migration must publish a portable manifest");
        };
        assert_eq!(published.entrypoint, "Old.exe");
        let release = published.latest_release().unwrap();
        assert_eq!(release.version, "1.0.0");
        assert_eq!(release.artifact.format, ArtifactFormat::Zip);
        let archive_path = manifest_path.parent().unwrap().join(&release.artifact.url);
        assert!(archive_path.is_file());
        assert_eq!(
            compute_file_sha256(&archive_path).unwrap(),
            release.artifact.sha256
        );
        let mut archive = zip::ZipArchive::new(fs::File::open(&archive_path).unwrap()).unwrap();
        let mut archived_exe = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name("Old.exe").unwrap(), &mut archived_exe).unwrap();
        assert_eq!(archived_exe, installed_exe);
        assert_eq!(fs::read(installed_dir.join("Old.exe")).unwrap(), installed_exe);
        assert_eq!(
            AppManifest::from_json_bytes(&fs::read(input_app_dir.join("manifest.json")).unwrap())
                .unwrap()
                .latest_version(),
            "2.0.0"
        );
        let catalog =
            Catalog::from_json_bytes(&fs::read(target_repo.path().join("catalog.json")).unwrap()).unwrap();
        assert_eq!(catalog.apps[0].id, app_id);
        assert_eq!(catalog.apps[0].latest_version, "1.0.0");
    }

    #[tokio::test]
    async fn source_toggle_refreshes_store_and_persists_cache_ownership() {
        let root = TempDir::new().unwrap();
        let repo = TempDir::new().unwrap();
        let app_dir = repo.path().join("apps/source-toggle-app");
        fs::create_dir_all(&app_dir).unwrap();
        let exe = b"source-owned app";
        fs::write(app_dir.join("app.exe"), exe).unwrap();
        let manifest = AppManifest::Portable(PortableManifest {
            schema_version: 1,
            id: "source-toggle-app".to_owned(),
            name: "Source Toggle App".to_owned(),
            default_subdir: "Tools/source-toggle-app".to_owned(),
            allow_custom_dir: true,
            entrypoint: "app.exe".to_owned(),
            default_args: vec![],
            env: Default::default(),
            keep_paths: vec![],
            category: None,
            summary: None,
            tags: vec![],
            create_desktop_shortcut: false,
            create_start_menu_shortcut: false,
            releases: vec![PortableRelease {
                version: "1.0.0".to_owned(),
                published_at: Utc::now(),
                release_notes: String::new(),
                artifact: Artifact {
                    url: "app.exe".to_owned(),
                    format: ArtifactFormat::RawExe,
                    size: exe.len() as u64,
                    uncompressed_size: None,
                    sha256: sha256_hex(exe),
                },
                strip_components: 0,
            }],
        });
        fs::write(
            app_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        packager::build_catalog(repo.path(), "Toggle Test Repo", None).unwrap();

        let layout = PathLayout::portable(root.path().to_owned());
        layout.ensure_dirs().unwrap();
        let config = drydock_manifest::DrydockConfig {
            sources: vec![
                SourceConfig {
                    id: drydock_manifest::BUILTIN_REPOSITORY_ID.to_owned(),
                    name: "Drydock 内部仓库".to_owned(),
                    kind: SourceKind::Smb,
                    url: drydock_manifest::BUILTIN_REPOSITORY_URL.to_owned(),
                    priority: 5,
                    enabled: false,
                },
                SourceConfig {
                    id: "toggle-local".to_owned(),
                    name: "Toggle Test Repo".to_owned(),
                    kind: SourceKind::Local,
                    url: repo.path().display().to_string(),
                    priority: 1,
                    enabled: true,
                },
            ],
            ..Default::default()
        };
        state_store::save_config(&layout, &config).unwrap();
        let engine = Engine::open(layout.clone()).unwrap();

        engine.refresh_catalog().await.unwrap();
        assert_eq!(engine.snapshot().catalog_apps.len(), 1);
        assert_eq!(engine.snapshot().catalog_apps[0].source_id, "toggle-local");

        engine.set_source_enabled("toggle-local", false).await.unwrap();
        assert!(engine.snapshot().catalog_apps.is_empty());
        drop(engine);

        let reopened = Engine::open(layout.clone()).unwrap();
        assert!(reopened.snapshot().catalog_apps.is_empty());
        reopened.set_source_enabled("toggle-local", true).await.unwrap();
        assert_eq!(reopened.snapshot().catalog_apps.len(), 1);
        assert_eq!(reopened.snapshot().catalog_apps[0].source_id, "toggle-local");
    }

    #[test]
    fn uninstall_on_protected_dir_preserves_launcher_and_siblings() {
        let root = TempDir::new().unwrap();
        let layout = PathLayout::portable(root.path().to_path_buf());
        fs::write(root.path().join("drydock.exe"), b"launcher").unwrap();
        fs::write(root.path().join("free-unity-hub.exe"), b"app").unwrap();
        fs::write(root.path().join("keep.txt"), b"important").unwrap();

        let mut state = drydock_manifest::LocalState::default();
        state.installed.insert(
            "legacy-root-install".to_owned(),
            drydock_manifest::InstalledEntry {
                kind: AppKind::Portable,
                version: "1.0.0".to_owned(),
                install_dir: drydock_manifest::StoredPath::Absolute {
                    path: root.path().display().to_string(),
                },
                entrypoint_rel: Some("free-unity-hub.exe".to_owned()),
                installed_at: Utc::now(),
                source_id: None,
                modules: Default::default(),
            },
        );

        installer::uninstall_app("legacy-root-install", &mut state, &layout).unwrap();
        assert!(!state.installed.contains_key("legacy-root-install"));
        assert!(!root.path().join("free-unity-hub.exe").exists());
        assert!(root.path().join("drydock.exe").exists());
        assert!(root.path().join("keep.txt").exists());
    }
}
