//! Exercise the real download/extraction pipeline using tiny inert ZIP fixtures.
//! Unselected modules deliberately point at missing files; no Unity executables run.
use std::fs;
use std::io::Write;
use std::path::Path;

use drydock_manifest::{
    AppManifest, Artifact, ArtifactFormat, DrydockConfig, SourceConfig, SourceKind, UnityBasePackage,
    UnityEditorManifest, UnityInstallSpec, UnityModule,
};
use tempfile::TempDir;

use crate::{Engine, InstallRequest, PathLayout, compute_file_sha256, packager, state_store};

fn archive(root: &Path, name: &str, entry: &str) -> Artifact {
    let path = root.join(name);
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    zip.start_file(entry, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"inert module selection fixture").unwrap();
    zip.finish().unwrap();
    Artifact {
        url: name.into(),
        format: ArtifactFormat::Zip,
        size: fs::metadata(&path).unwrap().len(),
        uncompressed_size: None,
        sha256: compute_file_sha256(&path).unwrap(),
    }
}

async fn install_case(with_android: bool) {
    let repo = TempDir::new().unwrap();
    let root = TempDir::new().unwrap();
    let app = repo.path().join("apps/selection-test");
    fs::create_dir_all(&app).unwrap();
    let base = archive(&app, "editor.zip", "Editor/Unity.exe");
    let missing = |name: &str| Artifact {
        url: name.into(),
        format: ArtifactFormat::Zip,
        size: 1,
        uncompressed_size: None,
        sha256: "1".repeat(64),
    };
    let android = if with_android {
        archive(&app, "android.zip", "AndroidPlayer/module.txt")
    } else {
        missing("android-is-not-available.zip")
    };
    let module = |id: &str, artifact: Artifact| UnityModule {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        parent: None,
        default_selected: true,
        depends_on: vec![],
        prerequisites: vec![],
        unity_hub_id: Some(id.into()),
        artifact,
        install: UnityInstallSpec::Archive {
            extract_to: "Editor/Data/PlaybackEngines".into(),
            strip_components: 0,
        },
    };
    let manifest = AppManifest::UnityEditor(UnityEditorManifest {
        schema_version: 1,
        id: "selection-test".into(),
        name: "Module selection test".into(),
        version: "6000.7.0f1".into(),
        changeset: None,
        default_subdir: "Unity/selection-test".into(),
        allow_custom_dir: true,
        entrypoint: "Editor/Unity.exe".into(),
        base: UnityBasePackage {
            artifact: base,
            install: UnityInstallSpec::Archive {
                extract_to: ".".into(),
                strip_components: 0,
            },
        },
        // Even default_selected=true must not override the user's submitted selection.
        modules: vec![
            module("android", android),
            module("ios", missing("ios-must-not-be-downloaded.zip")),
        ],
    });
    fs::write(
        app.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    packager::build_catalog(repo.path(), "Selection test", None).unwrap();

    let layout = PathLayout::portable(root.path().to_owned());
    layout.ensure_dirs().unwrap();
    let config = DrydockConfig {
        sources: vec![
            SourceConfig {
                id: drydock_manifest::BUILTIN_REPOSITORY_ID.into(),
                name: "Disabled built-in source".into(),
                kind: SourceKind::Local,
                url: repo.path().display().to_string(),
                priority: 5,
                enabled: false,
            },
            SourceConfig {
                id: "selection-local".into(),
                name: "Selection fixture".into(),
                kind: SourceKind::Local,
                url: repo.path().display().to_string(),
                priority: 1,
                enabled: true,
            },
        ],
        ..Default::default()
    };
    state_store::save_config(&layout, &config).unwrap();
    let engine = Engine::open(layout).unwrap();
    engine.refresh_catalog().await.unwrap();
    engine
        .install_app(InstallRequest {
            app_id: "selection-test".into(),
            custom_target_dir: None,
            unity_modules: if with_android {
                vec!["android".into()]
            } else {
                vec![]
            },
        })
        .await
        .unwrap();
    let snapshot = engine.snapshot();
    let installed = &snapshot.state.installed["selection-test"];
    assert!(!installed.modules.contains_key("ios"));
    assert_eq!(installed.modules.contains_key("android"), with_android);
    assert_eq!(installed.modules.len(), usize::from(with_android));
    let target = root.path().join("apps/Unity/selection-test");
    assert!(target.join("Editor/Unity.exe").is_file());
    assert_eq!(
        target
            .join("Editor/Data/PlaybackEngines/AndroidPlayer/module.txt")
            .is_file(),
        with_android
    );
}

#[tokio::test]
async fn android_install_does_not_download_or_install_unselected_ios() {
    install_case(true).await;
}

#[tokio::test]
async fn editor_only_installs_with_all_optional_packages_missing() {
    install_case(false).await;
}
