use super::*;
use crate::packager::{PortablePackOptions, build_catalog, pack_portable};
use drydock_manifest::{SignedKeypair, verify_bytes_signature};
use tempfile::TempDir;

fn fixture() -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("repository");
    let input = temp.path().join("sample.exe");
    fs::write(&input, b"same immutable fixture for both versions").unwrap();
    for version in ["1.0.0", "2.0.0"] {
        pack_portable(&PortablePackOptions {
            id: "sample-app".into(),
            name: "Sample".into(),
            version: version.into(),
            input: input.clone(),
            entrypoint: None,
            subdir: None,
            category: None,
            summary: None,
            tags: vec![],
            notes: String::new(),
            out_dir: root.join("apps/sample-app"),
        })
        .unwrap();
    }
    build_catalog(&root, "Test repository", None).unwrap();
    (temp, root)
}
fn request(root: &Path, version: Option<&str>) -> RemovePublishedRequest {
    let inventory = inspect_repository(root).unwrap();
    RemovePublishedRequest {
        repository: root.to_owned(),
        folder: inventory.apps[0].folder.clone(),
        expected_manifest_sha256: inventory.apps[0].manifest_sha256.clone(),
        version: version.map(str::to_owned),
        signing_key: None,
    }
}
fn catalog(root: &Path) -> Catalog {
    Catalog::from_json_bytes(&fs::read(root.join("catalog.json")).unwrap()).unwrap()
}

#[test]
fn inventory_reports_all_published_versions() {
    let (_temp, root) = fixture();
    let inventory = inspect_repository(&root).unwrap();
    assert_eq!(inventory.apps.len(), 1);
    assert_eq!(inventory.apps[0].versions, vec!["2.0.0", "1.0.0"]);
    assert!(!inventory.signed);
}

#[test]
fn removing_old_version_preserves_shared_payload_and_immutable_manifest() {
    let (_temp, root) = fixture();
    let old_catalog = catalog(&root);
    let old_snapshot = root.join(&old_catalog.apps[0].manifest);
    let bytes = fs::read(&old_snapshot).unwrap();
    let AppManifest::Portable(manifest) = AppManifest::from_json_bytes(&bytes).unwrap() else {
        panic!()
    };
    assert_eq!(
        manifest.releases[0].artifact.url,
        manifest.releases[1].artifact.url
    );
    let result = remove_published(&request(&root, Some("1.0.0"))).unwrap();
    assert!(!result.app_removed);
    assert_eq!(result.remaining_versions, 1);
    assert_eq!(fs::read(old_snapshot).unwrap(), bytes);
    assert!(
        root.join("apps/sample-app")
            .join(&manifest.releases[0].artifact.url)
            .is_file()
    );
    assert!(result.backup_dir.join("manifest.json").is_file());
    assert_eq!(catalog(&root).apps[0].latest_version, "2.0.0");
}

#[test]
fn removing_latest_version_updates_catalog_hash_and_falls_back() {
    let (_temp, root) = fixture();
    remove_published(&request(&root, Some("2.0.0"))).unwrap();
    let next = catalog(&root);
    assert_eq!(next.apps[0].latest_version, "1.0.0");
    let bytes = fs::read(root.join(&next.apps[0].manifest)).unwrap();
    assert_eq!(
        next.apps[0].manifest_sha256.as_deref(),
        Some(sha256_hex(&bytes).as_str())
    );
    assert_eq!(inspect_repository(&root).unwrap().apps[0].versions, vec!["1.0.0"]);
}

#[test]
fn removing_last_version_unpublishes_the_application() {
    let (_temp, root) = fixture();
    remove_published(&request(&root, Some("1.0.0"))).unwrap();
    let result = remove_published(&request(&root, Some("2.0.0"))).unwrap();
    assert!(result.app_removed);
    assert_eq!(result.remaining_versions, 0);
    assert!(catalog(&root).apps.is_empty());
    assert!(inspect_repository(&root).unwrap().apps.is_empty());
}

#[test]
fn removed_app_does_not_reappear_when_catalog_is_rebuilt() {
    let (_temp, root) = fixture();
    remove_published(&request(&root, None)).unwrap();
    build_catalog(&root, "Test repository", None).unwrap();
    assert!(catalog(&root).apps.is_empty());
    assert!(root.join("apps/sample-app").is_dir());
    assert!(!root.join("apps/sample-app/manifest.json").exists());
}

#[test]
fn stale_confirmation_is_rejected_without_mutation() {
    let (_temp, root) = fixture();
    let old = request(&root, None);
    remove_published(&request(&root, Some("1.0.0"))).unwrap();
    let before = fs::read(root.join("catalog.json")).unwrap();
    assert!(remove_published(&old).is_err());
    assert_eq!(fs::read(root.join("catalog.json")).unwrap(), before);
    assert_eq!(inspect_repository(&root).unwrap().apps[0].versions, vec!["2.0.0"]);
}

#[test]
fn traversal_and_nonexistent_versions_are_rejected() {
    let (_temp, root) = fixture();
    let before = fs::read(root.join("catalog.json")).unwrap();
    let mut removal = request(&root, None);
    removal.folder = "../sample-app".into();
    assert!(remove_published(&removal).is_err());
    assert!(remove_published(&request(&root, Some("9.0.0"))).is_err());
    assert_eq!(fs::read(root.join("catalog.json")).unwrap(), before);
}

#[test]
fn signed_repository_requires_original_signing_key() {
    let (temp, root) = fixture();
    let key = SignedKeypair::generate();
    let path = temp.path().join("signing.key");
    fs::write(&path, &key.secret_key_base64).unwrap();
    build_catalog(&root, "Test repository", Some(&path)).unwrap();
    let before = fs::read(root.join("catalog.json")).unwrap();
    assert!(remove_published(&request(&root, None)).is_err());
    let mut removal = request(&root, None);
    let wrong = temp.path().join("wrong.key");
    fs::write(&wrong, SignedKeypair::generate().secret_key_base64).unwrap();
    removal.signing_key = Some(wrong);
    assert!(remove_published(&removal).is_err());
    assert_eq!(fs::read(root.join("catalog.json")).unwrap(), before);
    removal.signing_key = Some(path);
    remove_published(&removal).unwrap();
    verify_bytes_signature(
        &key.public_key_bytes,
        &fs::read(root.join("catalog.json")).unwrap(),
        &fs::read_to_string(root.join("catalog.json.sig")).unwrap(),
    )
    .unwrap();
}

#[test]
fn catalog_commit_failure_restores_editable_manifest() {
    let (_temp, root) = fixture();
    let removal = request(&root, Some("2.0.0"));
    let before = fs::read(root.join("catalog.json")).unwrap();
    let manifest = fs::read(root.join("apps/sample-app/manifest.json")).unwrap();
    fs::create_dir(root.join("catalog.tmp")).unwrap();
    assert!(remove_published(&removal).is_err());
    assert_eq!(fs::read(root.join("catalog.json")).unwrap(), before);
    assert_eq!(
        fs::read(root.join("apps/sample-app/manifest.json")).unwrap(),
        manifest
    );
}

#[test]
fn app_removal_failure_restores_manifest_and_index() {
    let (_temp, root) = fixture();
    let removal = request(&root, None);
    fs::create_dir(root.join("catalog.tmp")).unwrap();
    assert!(remove_published(&removal).is_err());
    assert_eq!(inspect_repository(&root).unwrap().apps[0].versions.len(), 2);
    assert_eq!(catalog(&root).apps.len(), 1);
}

#[test]
fn removing_duplicate_last_version_labels_unpublishes_instead_of_writing_empty_releases() {
    let (_temp, root) = fixture();
    let path = root.join("apps/sample-app/manifest.json");
    let AppManifest::Portable(mut manifest) =
        AppManifest::from_json_bytes(&fs::read(&path).unwrap()).unwrap()
    else {
        panic!()
    };
    manifest.releases = vec![manifest.releases[0].clone(), manifest.releases[0].clone()];
    fs::write(
        &path,
        serde_json::to_vec_pretty(&AppManifest::Portable(manifest)).unwrap(),
    )
    .unwrap();
    let result = remove_published(&request(&root, Some("2.0.0"))).unwrap();
    assert!(result.app_removed);
    assert!(catalog(&root).apps.is_empty());
    assert!(!path.exists());
}
