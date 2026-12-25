use super::*;
use crate::state_store::save_config;
use crate::{Engine, InstallRequest, PathLayout};
use std::fs;
use std::io::{Cursor, Write};

fn recipe() -> GithubRecipe {
    GithubRecipe {
        repository: GithubRepository::parse("Example/Editor").unwrap(),
        name: "Example Editor".into(),
        channel: GithubChannel::Stable,
        asset_pattern: "editor-*-windows-x64.zip".into(),
        mode: GithubInstallMode::PortableZip,
        entrypoint: "Editor.exe".into(),
        strip_components: 0,
        keep_paths: vec!["settings.json".into()],
        minimum_version: None,
        recommended_version: None,
    }
}
fn release(tag: &str) -> GithubRelease {
    GithubRelease {
        id: 1,
        tag_name: tag.into(),
        name: None,
        body: Some("Release notes".into()),
        draft: false,
        prerelease: false,
        published_at: Some("2026-01-01T00:00:00Z".parse().unwrap()),
        assets: vec![GithubAsset {
            id: 100,
            name: format!("editor-{tag}-windows-x64.zip"),
            size: 10,
            browser_download_url: format!(
                "https://github.com/example/editor/releases/download/{tag}/editor-{tag}-windows-x64.zip"
            ),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
            state: "uploaded".into(),
        }],
    }
}
fn subscription() -> GithubSubscription {
    GithubSubscription {
        recipe: recipe(),
        release: release("v1.0.0"),
        etag: None,
        checked_at: Utc::now(),
        error: None,
        known_tags: BTreeMap::new(),
        paused: false,
    }
}
#[test]
fn repository_urls_are_normalized_without_credentials_or_path_injection() {
    assert_eq!(
        GithubRepository::parse("https://github.com/Example/Editor.git/releases/")
            .unwrap()
            .slug(),
        "example/editor"
    );
    for bad in [
        "https://evil.example/example/editor",
        "https://token@github.com/example/editor",
        "http://github.com/example/editor",
        "https://github.com/example/editor?token=secret",
        "a/../x",
        "a/%2f",
        "https://github.com/a/b/issues",
        "../b",
        "a/b/c",
    ] {
        assert!(GithubRepository::parse(bad).is_err(), "{bad}");
    }
    assert_ne!(
        GithubRepository::parse("a-b/c").unwrap().id(),
        GithubRepository::parse("a/b-c").unwrap().id()
    );
}
#[test]
fn wildcard_selection_is_unique_and_preserves_architecture() {
    let mut rel = release("v1.0.0");
    let mut arm = rel.assets[0].clone();
    arm.name = "editor-v1.0.0-windows-arm64.zip".into();
    arm.id = 101;
    rel.assets.push(arm);
    assert_eq!(select_asset(&recipe(), &rel).unwrap().id, 100);
    let mut any = recipe();
    any.asset_pattern = "*.zip".into();
    assert!(select_asset(&any, &rel).is_err());
    any.asset_pattern = "missing*.zip".into();
    assert!(select_asset(&any, &rel).is_err());
    assert!(filename_matches("Tool-?-*.ZIP", "tool-a-x64.zip"));
    assert_eq!(
        suggest_asset_pattern("editor-1.2.3-x64.zip", "v1.2.3"),
        "editor-*-x64.zip"
    );
}
#[test]
fn minimum_version_policy_blocks_older_releases_and_accepts_equal_or_newer() {
    let mut configured = recipe();
    configured.minimum_version = Some("1.2.0".into());
    assert!(release_manifest(&configured, &release("v1.1.9")).is_err());
    assert!(release_manifest(&configured, &release("v1.2.0")).is_ok());
    assert!(release_manifest(&configured, &release("v1.3.0")).is_ok());
    configured.recommended_version = Some("1.4.0".into());
    assert!(configured.validate().is_ok());
    configured.minimum_version = Some("nightly".into());
    assert!(configured.validate().is_err());
}

#[test]
fn missing_digest_wrong_origin_and_unfinished_assets_are_blocked() {
    for change in 0..4 {
        let mut rel = release("v1.0.0");
        match change {
            0 => rel.assets[0].digest = None,
            1 => rel.assets[0].browser_download_url = "https://example.com/malware.zip".into(),
            2 => {
                rel.assets[0].browser_download_url =
                    "https://github.com/another/project/releases/download/v1/file.zip".into()
            }
            _ => rel.assets[0].state = "new".into(),
        };
        assert!(release_manifest(&recipe(), &rel).is_err());
    }
}
#[test]
fn mode_and_entrypoint_are_explicit_not_guessed_from_exe() {
    let mut config = recipe();
    let mut rel = release("v1.0.0");
    config.asset_pattern = "setup.exe".into();
    rel.assets[0].name = "setup.exe".into();
    assert!(release_manifest(&config, &rel).is_err());
    config.mode = GithubInstallMode::ExeInstaller;
    let AppManifest::Installer(manifest) = release_manifest(&config, &rel).unwrap() else {
        panic!("expected installer")
    };
    assert!(manifest.requires_elevation);
    assert!(manifest.install.args.is_empty());
    assert!(manifest.detect.is_none());
    config.mode = GithubInstallMode::StandaloneExe;
    config.entrypoint = "../escape.exe".into();
    assert!(release_manifest(&config, &rel).is_err());
}
#[test]
fn stable_channel_rejects_prerelease_and_draft() {
    let mut rel = release("v2.0.0");
    rel.prerelease = true;
    assert!(release_manifest(&recipe(), &rel).is_err());
    let mut config = recipe();
    config.channel = GithubChannel::Preview;
    assert!(release_manifest(&config, &rel).is_ok());
    rel.draft = true;
    assert!(release_manifest(&config, &rel).is_err());
}
#[test]
fn same_tag_asset_replacement_requires_review() {
    let item = subscription();
    let mut rel = item.release.clone();
    rel.assets[0].id += 1;
    assert!(service::accept_refresh(&item, &rel).is_err());
    rel = item.release.clone();
    rel.assets[0].digest = Some(format!("sha256:{}", "b".repeat(64)));
    assert!(service::accept_refresh(&item, &rel).is_err());
}
#[test]
fn semantic_versions_do_not_offer_downgrades_or_metadata_updates() {
    let mut item = subscription();
    item.release.tag_name = "v1.10.0".into();
    assert!(item.has_update("v1.9.0"));
    assert!(!item.has_update("v2.0.0"));
    item.release.tag_name = "v1.0.0+two".into();
    assert!(!item.has_update("v1.0.0+one"));
    item.paused = true;
    assert!(!item.has_update("v0.1.0"));
}
#[test]
fn non_semver_tags_require_known_published_order() {
    let mut item = subscription();
    item.release.tag_name = "build-new".into();
    assert!(!item.has_update("build-old"));
    item.known_tags
        .insert("build-old".into(), "2025-12-01T00:00:00Z".parse().unwrap());
    assert!(item.has_update("build-old"));
}
#[test]
fn local_recipe_rejects_root_preservation_and_script_entrypoints() {
    let mut config = recipe();
    config.keep_paths = vec![".".into()];
    assert!(config.validate().is_err());
    config.keep_paths.clear();
    config.entrypoint = "install.ps1".into();
    assert!(config.validate().is_err());
}
#[tokio::test]
async fn subscriptions_persist_and_unsubscribing_never_removes_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let service = GithubService::open(dir.path()).unwrap();
    let id = service.subscribe(recipe(), release("v1.0.0")).await.unwrap();
    fs::write(dir.path().join("do-not-delete.exe"), b"user data").unwrap();
    service.set_paused(&id, true).await.unwrap();
    let reopened = GithubService::open(dir.path()).unwrap();
    assert!(reopened.snapshot().find(&id).unwrap().paused);
    reopened.remove(&id).await.unwrap();
    assert!(fs::read(dir.path().join("do-not-delete.exe")).is_ok());
    assert!(reopened.snapshot().subscriptions.is_empty());
}
fn cached_zip(layout: &PathLayout, tag: &str) -> GithubRelease {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        zip.start_file("Editor.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(tag.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let bytes = buffer.into_inner();
    let hash = sha256_hex(&bytes);
    fs::create_dir_all(layout.downloads_dir()).unwrap();
    fs::write(layout.downloads_dir().join(format!("{hash}.zip")), &bytes).unwrap();
    let mut rel = release(tag);
    rel.assets[0].digest = Some(format!("sha256:{hash}"));
    rel.assets[0].size = bytes.len() as u64;
    rel
}
#[tokio::test]
async fn engine_installs_and_updates_reviewed_github_asset_preserving_config() {
    let root = tempfile::tempdir().unwrap();
    let layout = PathLayout::portable(root.path().to_owned());
    layout.ensure_dirs().unwrap();
    let mut config = drydock_manifest::DrydockConfig::default();
    for source in &mut config.sources {
        source.enabled = false;
    }
    save_config(&layout, &config).unwrap();
    let engine = Engine::open(layout.clone()).unwrap();
    let initial = cached_zip(&layout, "v1.0.0");
    let id = engine.subscribe_github(recipe(), initial).await.unwrap();
    assert!(
        engine
            .snapshot()
            .catalog_apps
            .iter()
            .any(|entry| entry.summary.id == id)
    );
    let reviewed = engine.snapshot().manifests[&id].clone();
    engine
        .install_reviewed_app(
            InstallRequest {
                app_id: id.clone(),
                custom_target_dir: None,
                unity_modules: vec![],
            },
            reviewed.clone(),
        )
        .await
        .unwrap();
    let directory = layout.resolve_stored_path(&engine.snapshot().state.installed[&id].install_dir);
    fs::write(directory.join("settings.json"), b"important configuration").unwrap();
    let next = cached_zip(&layout, "v1.1.0");
    engine.subscribe_github(recipe(), next).await.unwrap();
    assert!(engine.snapshot().app_has_update(&id));
    assert!(
        engine
            .install_reviewed_app(
                InstallRequest {
                    app_id: id.clone(),
                    custom_target_dir: None,
                    unity_modules: vec![]
                },
                reviewed
            )
            .await
            .is_err()
    );
    let reviewed = engine.snapshot().manifests[&id].clone();
    engine
        .install_reviewed_app(
            InstallRequest {
                app_id: id.clone(),
                custom_target_dir: None,
                unity_modules: vec![],
            },
            reviewed,
        )
        .await
        .unwrap();
    assert_eq!(fs::read(directory.join("Editor.exe")).unwrap(), b"v1.1.0");
    assert_eq!(
        fs::read(directory.join("settings.json")).unwrap(),
        b"important configuration"
    );
    engine.remove_github(&id).await.unwrap();
    assert!(engine.snapshot().state.installed.contains_key(&id));
    assert!(directory.join("Editor.exe").is_file());
}

#[test]
fn architecture_change_is_not_silently_accepted_by_a_broad_rule() {
    let mut item = subscription();
    item.recipe.asset_pattern = "editor-*.zip".into();
    let mut next = release("v1.1.0");
    next.assets[0].name = "editor-v1.1.0-windows-x86.zip".into();
    assert!(service::accept_refresh(&item, &next).is_err());
    assert_eq!(
        asset_target("bat-v1-x86_64-pc-windows-msvc.zip"),
        (Some("Windows"), Some("x64"))
    );
    assert_eq!(
        asset_target("app-aarch64-apple-darwin.zip"),
        (Some("macOS"), Some("ARM64"))
    );
}

#[test]
fn explicit_non_windows_assets_are_rejected() {
    let mut config = recipe();
    config.asset_pattern = "*.zip".into();
    let mut rel = release("v1.0.0");
    rel.assets[0].name = "app-linux-x64.zip".into();
    assert!(select_asset(&config, &rel).is_err());
}

#[test]
fn preserved_path_must_not_escape_install_directory() {
    let mut config = recipe();
    config.keep_paths = vec!["../outside".into()];
    assert!(config.validate().is_err());
    config.keep_paths = vec!["C:/outside".into()];
    assert!(config.validate().is_err());
}

#[tokio::test]
#[ignore = "explicit live public API metadata-only smoke test"]
async fn public_api_metadata_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let service = GithubService::open(dir.path()).unwrap();
    let release = service
        .inspect("sharkdp/bat", GithubChannel::Stable)
        .await
        .unwrap();
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name.contains("x86_64-pc-windows-msvc.zip"))
        .unwrap();
    asset
        .validate(&GithubRepository::parse("sharkdp/bat").unwrap())
        .unwrap();
    assert!(asset.sha256().is_some());
    println!(
        "PUBLIC_METADATA_ONLY repo=sharkdp/bat tag={} assets={} selected={} bytes={} sha256_present=true",
        release.tag_name,
        release.assets.len(),
        asset.name,
        asset.size
    );
    assert!(service.snapshot().subscriptions.is_empty());
}

#[tokio::test]
async fn damaged_subscription_file_does_not_prevent_startup_or_get_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("github-subscriptions.json");
    let original = b"{ partially written user data";
    fs::write(&path, original).unwrap();
    let service = GithubService::open(root.path()).unwrap();
    assert!(service.snapshot().load_error.is_some());
    assert!(service.subscribe(recipe(), release("v1.0.0")).await.is_err());
    assert!(service.remove("missing").await.is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[tokio::test]
async fn invalid_cached_release_enters_read_only_recovery_without_erasing_file() {
    let root = tempfile::tempdir().unwrap();
    let mut item = subscription();
    item.recipe.minimum_version = Some("9.0.0".into());
    let bytes = serde_json::to_vec(&serde_json::json!({"subscriptions":[item]})).unwrap();
    let path = root.path().join("github-subscriptions.json");
    fs::write(&path, &bytes).unwrap();
    let service = GithubService::open(root.path()).unwrap();
    assert!(service.snapshot().load_error.is_some());
    assert_eq!(fs::read(path).unwrap(), bytes);
}
