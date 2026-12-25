use super::{
    RepairUnityRequest, build_catalog, pack_unity, publish_unity_package, repair_unity_publication,
    scan_unity_package,
};
use drydock_manifest::{
    AppManifest, Catalog, SignedKeypair, UnityEditorManifest, sha256_hex, verify_bytes_signature,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const VERSION: &str = "6000.7.1f1";
fn put(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, relative.as_bytes()).unwrap();
}
fn source(root: &Path, modules: &[&str]) -> PathBuf {
    let source = root.join("source");
    put(&source, &format!("01-编辑器/UnitySetup64-{VERSION}.exe"));
    for name in modules {
        put(
            &source,
            &format!("02-平台模块/UnitySetup-{name}-Support-for-Editor-{VERSION}.exe"),
        );
    }
    source
}
fn read_unity(path: &Path) -> UnityEditorManifest {
    let AppManifest::UnityEditor(manifest) = AppManifest::from_json_bytes(&fs::read(path).unwrap()).unwrap()
    else {
        panic!("not unity");
    };
    manifest
}
fn old_publication(root: &Path) -> (PathBuf, RepairUnityRequest) {
    let source = source(
        root,
        &[
            "Android",
            "iOS",
            "WebGL",
            "Windows-IL2CPP",
            "Linux-Mono",
            "Windows-Server",
        ],
    );
    let repo = root.join("repo");
    let folder = format!("unity-{VERSION}");
    let app = repo.join("apps").join(&folder);
    let path = publish_unity_package(VERSION, None, &source, &app).unwrap();
    let mut old = read_unity(&path);
    old.modules.retain(|m| matches!(m.id.as_str(), "android" | "ios"));
    old.modules[0].default_selected = true;
    let bytes = serde_json::to_vec_pretty(&AppManifest::UnityEditor(old)).unwrap();
    fs::write(&path, &bytes).unwrap();
    build_catalog(&repo, "Fixture", None).unwrap();
    (
        app,
        RepairUnityRequest {
            repository: repo,
            folder,
            expected_manifest_sha256: sha256_hex(&bytes),
            signing_key: None,
        },
    )
}

#[test]
fn discovers_all_platform_families_and_backend_variants() {
    let root = tempfile::tempdir().unwrap();
    let tokens = [
        "Android",
        "iOS",
        "tvOS",
        "VisionOS",
        "WebGL",
        "Windows-IL2CPP",
        "Windows-Server",
        "Universal-Windows-Platform",
        "Linux-Mono",
        "Linux-IL2CPP",
        "Linux-Server",
        "Mac-Mono",
        "Mac-Server",
        "Windows-CoreCLR",
        "Mac-CoreCLR",
        "Linux-CoreCLR",
        "Windows-Server-CoreCLR",
        "Mac-Server-CoreCLR",
        "Linux-Server-CoreCLR",
    ];
    let source = source(root.path(), &tokens);
    let scan = scan_unity_package(&source).unwrap();
    scan.ensure_publishable().unwrap();
    assert_eq!(scan.modules.len(), tokens.len());
    assert!(scan.modules.iter().any(|m| m.id == "windows-server-coreclr"));
    let output = root.path().join("repo/apps/unity-6000.7.1f1");
    let path = publish_unity_package(VERSION, None, &source, &output).unwrap();
    let manifest = read_unity(&path);
    assert_eq!(manifest.modules.len(), tokens.len());
    assert!(manifest.modules.iter().all(|m| !m.default_selected));
    assert!(
        fs::read_to_string(output.join("IMPORT-REPORT.txt"))
            .unwrap()
            .contains("windows-server-coreclr")
    );
}

#[test]
fn scans_nested_modules_and_case_insensitive_installer_names() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &[]);
    put(
        &source,
        "02-平台模块/Linux/UNITYSETUP-LINUX-IL2CPP-SUPPORT-FOR-EDITOR-6000.7.1F1.EXE",
    );
    let scan = scan_unity_package(&source).unwrap();
    assert_eq!(scan.modules[0].id, "linux-il2cpp");
    assert!(scan.modules[0].relative_path.contains("/Linux/"));
}

#[test]
fn legacy_flat_packager_uses_the_same_discovery() {
    let root = tempfile::tempdir().unwrap();
    put(root.path(), "UnitySetup64-6000.7.1f1.exe");
    put(
        root.path(),
        "UnitySetup-Linux-Server-Support-for-Editor-6000.7.1f1.exe",
    );
    let path = pack_unity(VERSION, None, root.path()).unwrap();
    assert_eq!(read_unity(&path).modules[0].id, "linux-server");
}

#[test]
fn unknown_packages_are_visible_and_block_publication_before_copying() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &["Android"]);
    put(&source, "02-平台模块/unknown-sdk.zip");
    put(&source, "02-平台模块/notes.txt");
    let scan = scan_unity_package(&source).unwrap();
    assert_eq!(scan.unrecognized_files, ["02-平台模块/unknown-sdk.zip"]);
    assert_eq!(scan.auxiliary_files, ["02-平台模块/notes.txt"]);
    let output = root.path().join("repo/apps/unity-6000.7.1f1");
    assert!(
        publish_unity_package(VERSION, None, &source, &output)
            .unwrap_err()
            .to_string()
            .contains("unknown-sdk.zip")
    );
    assert!(!output.exists());
}

#[test]
fn duplicate_modules_and_alias_collisions_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &["Web", "WebGL"]);
    assert!(
        scan_unity_package(&source)
            .unwrap_err()
            .to_string()
            .contains("多个包")
    );
}

#[test]
fn mismatched_component_versions_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &[]);
    put(
        &source,
        "02-平台模块/UnitySetup-Windows-IL2CPP-Support-for-Editor-6000.7.0f1.exe",
    );
    assert!(
        scan_unity_package(&source)
            .unwrap_err()
            .to_string()
            .contains("版本")
    );
}

#[test]
fn editor_only_is_valid_but_orphan_android_tools_are_not() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &[]);
    assert!(scan_unity_package(&source).unwrap().modules.is_empty());
    put(&source, "02-平台模块/open-jdk-win-x64.zip");
    assert!(
        scan_unity_package(&source)
            .unwrap_err()
            .to_string()
            .contains("android")
    );
}

#[test]
fn auxiliary_directories_do_not_create_install_modules() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &["iOS"]);
    put(&source, "03-auxiliary/other.exe");
    put(
        &source,
        "04-脚本/UnitySetup-WebGL-Support-for-Editor-6000.7.1f1.exe",
    );
    let scan = scan_unity_package(&source).unwrap();
    assert_eq!(scan.modules.len(), 1);
    assert!(scan.unrecognized_files.is_empty());
}

#[test]
fn multiple_editor_installers_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let source = source(root.path(), &[]);
    put(&source, "01-编辑器/UnitySetup64-6000.7.0f1.exe");
    assert!(
        scan_unity_package(&source)
            .unwrap_err()
            .to_string()
            .contains("只能有一个")
    );
}

#[test]
fn metadata_repair_adds_missing_modules_preserves_rules_and_payloads() {
    let root = tempfile::tempdir().unwrap();
    let (app, request) = old_publication(root.path());
    let old_catalog =
        Catalog::from_json_bytes(&fs::read(request.repository.join("catalog.json")).unwrap()).unwrap();
    let old_snapshot = fs::read(request.repository.join(&old_catalog.apps[0].manifest)).unwrap();
    let package = app.join("02-平台模块/UnitySetup-WebGL-Support-for-Editor-6000.7.1f1.exe");
    let payload = fs::read(&package).unwrap();
    let result = repair_unity_publication(&request).unwrap();
    assert_eq!(result.added_modules.len(), 4);
    assert_eq!(result.total_modules, 6);
    assert!(result.backup_dir.unwrap().join("manifest.json").is_file());
    let repaired = read_unity(&app.join("manifest.json"));
    assert!(repaired.modules[0].default_selected);
    assert_eq!(fs::read(package).unwrap(), payload);
    assert_eq!(
        fs::read(request.repository.join(&old_catalog.apps[0].manifest)).unwrap(),
        old_snapshot
    );
    let catalog =
        Catalog::from_json_bytes(&fs::read(request.repository.join("catalog.json")).unwrap()).unwrap();
    let bytes = fs::read(request.repository.join(&catalog.apps[0].manifest)).unwrap();
    assert_eq!(
        catalog.apps[0].manifest_sha256.as_deref(),
        Some(sha256_hex(&bytes).as_str())
    );
    let mut again = request.clone();
    again.expected_manifest_sha256 = sha256_hex(&fs::read(app.join("manifest.json")).unwrap());
    assert!(repair_unity_publication(&again).unwrap().backup_dir.is_none());
}

#[test]
fn stale_repair_confirmation_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let (app, mut request) = old_publication(root.path());
    let original = fs::read(app.join("manifest.json")).unwrap();
    request.expected_manifest_sha256 = "0".repeat(64);
    assert!(repair_unity_publication(&request).is_err());
    assert_eq!(fs::read(app.join("manifest.json")).unwrap(), original);
}

#[test]
fn failed_catalog_repair_restores_metadata() {
    let root = tempfile::tempdir().unwrap();
    let (app, request) = old_publication(root.path());
    let manifest = fs::read(app.join("manifest.json")).unwrap();
    let catalog = fs::read(request.repository.join("catalog.json")).unwrap();
    fs::create_dir(request.repository.join("catalog.tmp")).unwrap();
    assert!(repair_unity_publication(&request).is_err());
    assert_eq!(fs::read(app.join("manifest.json")).unwrap(), manifest);
    assert_eq!(
        fs::read(request.repository.join("catalog.json")).unwrap(),
        catalog
    );
}

#[test]
fn signed_repair_requires_original_key_and_updates_signature() {
    let root = tempfile::tempdir().unwrap();
    let (_, mut request) = old_publication(root.path());
    let key = SignedKeypair::generate();
    let key_path = root.path().join("original.key");
    fs::write(&key_path, &key.secret_key_base64).unwrap();
    build_catalog(&request.repository, "Fixture", Some(&key_path)).unwrap();
    assert!(repair_unity_publication(&request).is_err());
    let wrong = root.path().join("wrong.key");
    fs::write(&wrong, SignedKeypair::generate().secret_key_base64).unwrap();
    request.signing_key = Some(wrong);
    assert!(repair_unity_publication(&request).is_err());
    request.signing_key = Some(key_path);
    repair_unity_publication(&request).unwrap();
    let payload = fs::read(request.repository.join("catalog.json")).unwrap();
    let signature = fs::read_to_string(request.repository.join("catalog.json.sig")).unwrap();
    verify_bytes_signature(&key.public_key_bytes, &payload, signature.trim()).unwrap();
}
