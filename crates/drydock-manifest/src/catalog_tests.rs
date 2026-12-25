use super::{Catalog, GithubRecommendation};

#[test]
fn old_catalogs_without_github_recommendations_remain_compatible() {
    let json = br#"{
        "schema_version":1,
        "repo_name":"Team",
        "generated_at":"2026-12-24T00:00:00Z",
        "apps":[]
    }"#;
    let catalog = Catalog::from_json_bytes(json).unwrap();
    assert!(catalog.github_apps.is_empty());
}

#[test]
fn team_recommendations_validate_and_roundtrip_in_shared_catalog() {
    let recommendation = GithubRecommendation {
        id: "team-bat".into(),
        name: "bat".into(),
        repository: "sharkdp/bat".into(),
        channel: "stable".into(),
        asset_pattern: "bat-*-x86_64-pc-windows-msvc.zip".into(),
        install_mode: "portable-zip".into(),
        entrypoint: "bat.exe".into(),
        strip_components: 1,
        keep_paths: vec![],
        description: "A cat clone with syntax highlighting".into(),
        category: "Developer tools".into(),
        policy: "recommended".into(),
        team_ids: vec![],
        minimum_version: None,
        recommended_version: None,
    };
    recommendation.validate().unwrap();
    let catalog = Catalog {
        schema_version: 1,
        repo_name: "Team".into(),
        generated_at: chrono::Utc::now(),
        launcher: None,
        apps: vec![],
        github_apps: vec![recommendation.clone()],
        github_categories: vec![],
        github_teams: vec![],
    };
    let bytes = serde_json::to_vec(&catalog).unwrap();
    let decoded = Catalog::from_json_bytes(&bytes).unwrap();
    assert_eq!(decoded.github_apps, vec![recommendation]);
}

#[test]
fn team_categories_and_recommendation_assignments_roundtrip() {
    let mut recommendation = GithubRecommendation {
        id: "team-bat".into(),
        name: "bat".into(),
        repository: "sharkdp/bat".into(),
        channel: "stable".into(),
        asset_pattern: "bat-*.zip".into(),
        install_mode: "portable-zip".into(),
        entrypoint: "bat.exe".into(),
        strip_components: 1,
        keep_paths: vec![],
        description: String::new(),
        category: "developer-tools".into(),
        policy: "required".into(),
        team_ids: vec!["client".into()],
        minimum_version: Some("1.2.0".into()),
        recommended_version: Some("1.4.0".into()),
    };
    let catalog = Catalog {
        schema_version: 1,
        repo_name: "Team".into(),
        generated_at: chrono::Utc::now(),
        launcher: None,
        apps: vec![],
        github_apps: vec![recommendation.clone()],
        github_categories: vec![super::GithubCategory {
            id: "developer-tools".into(),
            name: "开发工具".into(),
        }],
        github_teams: vec![super::GithubTeam {
            id: "client".into(),
            name: "客户端".into(),
            category_ids: vec!["developer-tools".into()],
        }],
    };
    catalog.validate().unwrap();
    let bytes = serde_json::to_vec(&catalog).unwrap();
    assert_eq!(
        Catalog::from_json_bytes(&bytes).unwrap().github_apps.remove(0),
        recommendation
    );
    recommendation.team_ids = vec!["unknown".into()];
    let invalid_catalog = Catalog {
        github_apps: vec![recommendation],
        ..catalog
    };
    assert!(invalid_catalog.validate().is_err());
}

#[test]
fn unsafe_team_recommendations_are_rejected() {
    let mut recommendation = GithubRecommendation {
        id: "team-bat".into(),
        name: "bat".into(),
        repository: "sharkdp/bat".into(),
        channel: "stable".into(),
        asset_pattern: "bat-*.zip".into(),
        install_mode: "portable-zip".into(),
        entrypoint: "../bat.exe".into(),
        strip_components: 1,
        keep_paths: vec![],
        description: String::new(),
        category: String::new(),
        policy: "recommended".into(),
        team_ids: vec![],
        minimum_version: None,
        recommended_version: None,
    };
    assert!(recommendation.validate().is_err());
    recommendation.entrypoint = "bat.exe".into();
    recommendation.repository = "https://evil.example/sharkdp/bat".into();
    assert!(recommendation.validate().is_err());
    recommendation.repository = "sharkdp/bat".into();
    recommendation.policy = "force-install".into();
    assert!(recommendation.validate().is_err());
}
