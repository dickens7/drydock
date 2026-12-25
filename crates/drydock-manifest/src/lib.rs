#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod app;
pub mod catalog;
pub mod config;
pub mod error;
pub mod launcher;
pub mod path;
pub mod signature;
pub mod state;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024; // 1 MiB
pub const MAX_SIGNATURE_BYTES: usize = 256;

pub use app::{
    AppManifest, Artifact, ArtifactFormat, DetectRule, InstallerManifest, NativeInstallSpec,
    PortableManifest, PortableRelease, UnityBasePackage, UnityEditorManifest, UnityInstallSpec, UnityModule,
};
pub use catalog::{
    AppKind, Catalog, CatalogAppSummary, GithubCategory, GithubRecommendation, GithubTeam, LauncherPointer,
};
pub use config::{
    BUILTIN_REPOSITORY_ID, BUILTIN_REPOSITORY_URL, CustomLocalApp, DownloadsConfig, DrydockConfig,
    ExternalUnityEditor, PathsConfig, SourceConfig, SourceKind, ThemePreference, UiConfig,
    UnityProjectConfig, UpdateConfig, builtin_repository_source,
};
pub use error::ManifestError;
pub use launcher::{ChannelRelease, LauncherManifest, PlatformBundle, SignedArtifact};
pub use path::{
    ResolvedTarget, resolve_manifest_ref, sanitize_user_path, validate_app_id, validate_rel_path,
};
pub use signature::{
    SignedKeypair, sha256_bytes, sha256_hex, sign_bytes_base64, sign_sha256_hex_base64,
    verify_and_parse_json, verify_bytes_signature, verify_sha256_signature,
};
pub use state::{
    InstalledEntry, InstalledModuleRecord, LaunchRecord, LocalState, StoredPath, UnityHubModuleEntry,
};
