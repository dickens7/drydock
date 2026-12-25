use std::fs;
use std::path::Path;

use drydock_manifest::{AppManifest, Catalog};

use super::build_catalog;
use super::unity_import::publish_unity_package;

fn put(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn imports_the_supplied_full_bundle_layout_and_registers_installable_editor() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("Unity6.7.0f1-full");
    let repo = temp.path().join("repository");
    let app = repo.join("apps/unity-6000.7.0f1");

    put(
        &source,
        "01-编辑器/UnitySetup64-6000.7.0f1.exe",
        b"editor-installer",
    );
    put(
        &source,
        "02-平台模块/UnitySetup-Android-Support-for-Editor-6000.7.0f1.exe",
        b"android-installer",
    );
    put(
        &source,
        "02-平台模块/UnitySetup-iOS-Support-for-Editor-6000.7.0f1.exe",
        b"ios-installer",
    );
    put(
        &source,
        "02-平台模块/android-ndk-r27c-windows.zip",
        b"ndk-archive",
    );
    put(&source, "02-平台模块/commandlinetools-21.zip", b"cmdline-archive");
    put(&source, "02-平台模块/open-jdk-win-x64.zip", b"jdk-archive");
    put(
        &source,
        "03-一键激活/Unity6.7-一键激活.zip",
        b"activation-resource",
    );
    put(
        &source,
        "04-脚本/install_platform_modules.ps1",
        b"Write-Output 'not executed'",
    );
    put(&source, "04-脚本/BuildAndroid67.cs", b"// auxiliary resource");

    let source_editor = fs::read(source.join("01-编辑器/UnitySetup64-6000.7.0f1.exe")).unwrap();
    let manifest_path = publish_unity_package("6000.7.0f1", None, &source, &app).unwrap();
    let AppManifest::UnityEditor(manifest) =
        AppManifest::from_json_bytes(&fs::read(&manifest_path).unwrap()).unwrap()
    else {
        panic!("expected Unity editor manifest");
    };

    assert_eq!(manifest.id, "unity-6000.7.0f1");
    assert_eq!(manifest.version, "6000.7.0f1");
    assert_eq!(manifest.name, "Unity 6.7.0f1");
    assert_eq!(manifest.default_subdir, "Unity/6.7.0f1");
    assert_eq!(
        manifest.base.artifact.url,
        "01-编辑器/UnitySetup64-6000.7.0f1.exe"
    );
    assert_eq!(
        fs::read(source.join("01-编辑器/UnitySetup64-6000.7.0f1.exe")).unwrap(),
        source_editor
    );
    assert_eq!(
        fs::read(app.join("03-一键激活/Unity6.7-一键激活.zip")).unwrap(),
        b"activation-resource"
    );
    assert_eq!(
        fs::read(app.join("04-脚本/install_platform_modules.ps1")).unwrap(),
        b"Write-Output 'not executed'"
    );

    let ids: Vec<_> = manifest.modules.iter().map(|module| module.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "android",
            "ios",
            "android-ndk",
            "android-command-line-tools",
            "android-open-jdk"
        ]
    );
    let ndk = manifest
        .modules
        .iter()
        .find(|module| module.id == "android-ndk")
        .unwrap();
    assert_eq!(ndk.artifact.url, "02-平台模块/android-ndk-r27c-windows.zip");
    assert_eq!(ndk.depends_on, ["android"]);
    assert_eq!(
        manifest
            .modules
            .iter()
            .find(|module| module.id == "ios")
            .unwrap()
            .artifact
            .url,
        "02-平台模块/UnitySetup-iOS-Support-for-Editor-6000.7.0f1.exe"
    );

    let (catalog_path, count) = build_catalog(&repo, "Unity Offline Repository", None).unwrap();
    let catalog = Catalog::from_json_bytes(&fs::read(catalog_path).unwrap()).unwrap();
    assert_eq!(count, 1);
    assert_eq!(catalog.apps[0].id, "unity-6000.7.0f1");
    assert_eq!(catalog.apps[0].latest_version, "6000.7.0f1");
}

#[test]
fn imports_editor_only_without_requiring_android() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("incomplete");
    let app = temp.path().join("repo/apps/unity-6000.7.0f1");
    put(&source, "01-编辑器/UnitySetup64-6000.7.0f1.exe", b"editor");
    let path = publish_unity_package("6000.7.0f1", None, &source, &app).unwrap();
    let AppManifest::UnityEditor(manifest) = AppManifest::from_json_bytes(&fs::read(path).unwrap()).unwrap()
    else {
        panic!("not unity");
    };
    assert!(manifest.modules.is_empty());
}
