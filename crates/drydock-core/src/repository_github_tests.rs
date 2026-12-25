use super::{catalog_fingerprint, set_github_recommendation};
use drydock_manifest::{Catalog, GithubRecommendation};
use std::fs;

fn recommendation() -> GithubRecommendation {
    GithubRecommendation {
        id: "team-bat".into(),
        name: "bat".into(),
        repository: "sharkdp/bat".into(),
        channel: "stable".into(),
        asset_pattern: "bat-*-x86_64-pc-windows-msvc.zip".into(),
        install_mode: "portable-zip".into(),
        entrypoint: "bat.exe".into(),
        strip_components: 1,
        keep_paths: vec![],
        description: "Terminal viewer".into(),
        category: "Developer tools".into(),
        policy: "recommended".into(),
        team_ids: vec![],
        minimum_version: None,
        recommended_version: None,
    }
}
fn repo() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let catalog = Catalog {
        schema_version: 1,
        repo_name: "Team".into(),
        generated_at: chrono::Utc::now(),
        launcher: None,
        apps: vec![],
        github_apps: vec![],
        github_categories: vec![],
        github_teams: vec![],
    };
    fs::write(
        temp.path().join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();
    temp
}

#[test]
fn team_recommendation_can_be_added_updated_and_removed_without_touching_apps() {
    let temp = repo();
    let (fingerprint, _, _) = catalog_fingerprint(temp.path()).unwrap();
    set_github_recommendation(temp.path(), &fingerprint, Some(recommendation()), None, None).unwrap();
    let (next, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].repository, "sharkdp/bat");
    let mut edited = recommendation();
    edited.description = "Updated by admins".into();
    set_github_recommendation(temp.path(), &next, Some(edited), None, None).unwrap();
    let (next, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert_eq!(items[0].description, "Updated by admins");
    set_github_recommendation(temp.path(), &next, None, Some("team-bat"), None).unwrap();
    let (_, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert!(items.is_empty());
}

#[test]
fn stale_team_admin_edits_are_rejected_without_overwriting_newer_catalog() {
    let temp = repo();
    let (fingerprint, _, _) = catalog_fingerprint(temp.path()).unwrap();
    set_github_recommendation(temp.path(), &fingerprint, Some(recommendation()), None, None).unwrap();
    let error =
        set_github_recommendation(temp.path(), &fingerprint, None, Some("team-bat"), None).unwrap_err();
    assert!(error.to_string().contains("已被其他管理员修改"));
    let (_, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert_eq!(items.len(), 1);
}

#[test]
fn category_and_team_directory_changes_preserve_recommendations_and_prune_removed_assignments() {
    let temp = repo();
    let (fingerprint, _, _) = catalog_fingerprint(temp.path()).unwrap();
    let categories = vec![drydock_manifest::GithubCategory {
        id: "developer-tools".into(),
        name: "开发工具".into(),
    }];
    let teams = vec![drydock_manifest::GithubTeam {
        id: "client".into(),
        name: "客户端".into(),
        category_ids: vec!["developer-tools".into()],
    }];
    super::set_github_directory(temp.path(), &fingerprint, categories, teams, None).unwrap();
    let (fingerprint, _, _) = catalog_fingerprint(temp.path()).unwrap();
    let mut item = recommendation();
    item.category = "developer-tools".into();
    item.team_ids = vec!["client".into()];
    set_github_recommendation(temp.path(), &fingerprint, Some(item), None, None).unwrap();
    let (_, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].team_ids, ["client"]);
}

#[test]
fn invalid_recommendations_do_not_mutate_shared_catalog() {
    let temp = repo();
    let (fingerprint, _, _) = catalog_fingerprint(temp.path()).unwrap();
    let mut invalid = recommendation();
    invalid.entrypoint = "../outside.exe".into();
    assert!(set_github_recommendation(temp.path(), &fingerprint, Some(invalid), None, None).is_err());
    let (after, items, _) = catalog_fingerprint(temp.path()).unwrap();
    assert_eq!(fingerprint, after);
    assert!(items.is_empty());
}
