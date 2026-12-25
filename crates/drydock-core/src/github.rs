//! GitHub Release subscriptions. Metadata is not executable installation advice:
//! an explicit local recipe selects exactly one asset and its installation mode.
mod client;
mod package_layout;
pub use package_layout::{CachedZipInspection, inspect_cached_github_zip, select_zip_for_inspection};
mod service;
#[cfg(test)]
mod tests;

use crate::{CatalogAppEntry, CoreError};
use chrono::{DateTime, Utc};
use drydock_manifest::{
    AppKind, AppManifest, Artifact, ArtifactFormat, CatalogAppSummary, InstallerManifest, NativeInstallSpec,
    PortableManifest, PortableRelease, sha256_hex, validate_rel_path,
};
use serde::{Deserialize, Serialize};
pub use service::GithubService;
use std::collections::BTreeMap;

pub const GITHUB_SOURCE: &str = "drydock-github-releases";
pub(super) fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Update(message.into())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRepository {
    pub owner: String,
    pub repo: String,
}
impl GithubRepository {
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        let text = input.trim().trim_end_matches('/');
        let path = if text.starts_with("https://") {
            let url = reqwest::Url::parse(text).map_err(|_| invalid("GitHub 地址格式无效"))?;
            if url.host_str() != Some("github.com")
                || url.port().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err(invalid(
                    "请使用 github.com 的项目地址，不支持镜像站、凭据或查询参数。",
                ));
            }
            url.path().trim_matches('/').to_owned()
        } else {
            text.to_owned()
        };
        let parts: Vec<_> = path.split('/').collect();
        if !(parts.len() == 2
            || (parts.len() == 3 && parts[2] == "releases")
            || (parts.len() == 4 && parts[2..] == ["releases", "latest"]))
        {
            return Err(invalid(
                "请输入 owner/repository 或 https://github.com/owner/repository",
            ));
        }
        let owner = parts[0];
        let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        if owner.is_empty()
            || owner.len() > 64
            || repo.is_empty()
            || repo.len() > 100
            || matches!(repo, "." | "..")
            || !owner.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !repo
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(invalid("GitHub 所有者或仓库名称无效。"));
        }
        Ok(Self {
            owner: owner.to_ascii_lowercase(),
            repo: repo.to_ascii_lowercase(),
        })
    }
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
    pub fn id(&self) -> String {
        format!("gh-{}", &sha256_hex(self.slug().as_bytes())[..24])
    }
    pub fn html_url(&self) -> String {
        format!("https://github.com/{}", self.slug())
    }
    pub fn validate(&self) -> Result<(), CoreError> {
        if Self::parse(&self.slug())? != *self {
            return Err(invalid("GitHub 项目标识未规范化"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GithubChannel {
    #[default]
    Stable,
    Preview,
}
impl GithubChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "稳定版",
            Self::Preview => "含预发布",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GithubInstallMode {
    #[default]
    PortableZip,
    StandaloneExe,
    ExeInstaller,
    MsiInstaller,
}
impl GithubInstallMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PortableZip => "绿色 ZIP",
            Self::StandaloneExe => "独立 EXE（非安装器）",
            Self::ExeInstaller => "EXE 安装器",
            Self::MsiInstaller => "MSI 安装器",
        }
    }
    pub fn portable(self) -> bool {
        matches!(self, Self::PortableZip | Self::StandaloneExe)
    }
    pub fn accepts(self, name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        match self {
            Self::PortableZip => n.ends_with(".zip"),
            Self::StandaloneExe | Self::ExeInstaller => n.ends_with(".exe"),
            Self::MsiInstaller => n.ends_with(".msi"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubAsset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub state: String,
}
impl GithubAsset {
    pub fn sha256(&self) -> Option<String> {
        let hash = self.digest.as_deref()?.strip_prefix("sha256:")?;
        (hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    }
    pub fn supported(&self) -> bool {
        [
            GithubInstallMode::PortableZip,
            GithubInstallMode::ExeInstaller,
            GithubInstallMode::MsiInstaller,
        ]
        .iter()
        .any(|mode| mode.accepts(&self.name))
    }
    pub fn validate(&self, repository: &GithubRepository) -> Result<(), CoreError> {
        if self.id == 0
            || self.size == 0
            || self.state != "uploaded"
            || self.name.is_empty()
            || self.name.len() > 255
            || self
                .name
                .chars()
                .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
            || self.name.ends_with(['.', ' '])
        {
            return Err(invalid(format!("Release 资产无效或尚未上传完成：{}", self.name)));
        }
        let url = reqwest::Url::parse(&self.browser_download_url).map_err(|_| invalid("资产下载地址无效"))?;
        let parts: Vec<_> = url.path_segments().into_iter().flatten().collect();
        if url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || parts.len() != 6
            || !parts[0].eq_ignore_ascii_case(&repository.owner)
            || !parts[1].eq_ignore_ascii_case(&repository.repo)
            || parts[2..4] != ["releases", "download"]
        {
            return Err(invalid(
                "资产不是此 GitHub 项目的 HTTPS Release 下载地址；已拒绝使用。",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubRelease {
    pub id: u64,
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}
impl GithubRelease {
    pub fn validate(&self, channel: GithubChannel) -> Result<(), CoreError> {
        if self.id == 0
            || self.draft
            || (channel == GithubChannel::Stable && self.prerelease)
            || self.published_at.is_none()
            || self.tag_name.trim().is_empty()
            || self.tag_name.len() > 200
            || self.tag_name.chars().any(char::is_control)
        {
            return Err(invalid(
                "Release 未正式发布、版本标签无效，或不属于所选更新通道。",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRecipe {
    pub repository: GithubRepository,
    pub name: String,
    pub channel: GithubChannel,
    /// Case-insensitive filename wildcard. Exactly one asset must match.
    pub asset_pattern: String,
    pub mode: GithubInstallMode,
    pub entrypoint: String,
    #[serde(default)]
    pub strip_components: usize,
    #[serde(default)]
    pub keep_paths: Vec<String>,
    #[serde(default)]
    pub minimum_version: Option<String>,
    #[serde(default)]
    pub recommended_version: Option<String>,
}
impl GithubRecipe {
    pub fn validate(&self) -> Result<(), CoreError> {
        self.repository.validate()?;
        if self.name.trim().is_empty()
            || self.name.len() > 120
            || self.asset_pattern.is_empty()
            || self.asset_pattern.len() > 255
            || self
                .asset_pattern
                .chars()
                .any(|c| c.is_control() || "/\\".contains(c))
            || self.strip_components > 8
        {
            return Err(invalid("请检查显示名称、资产文件名规则和解压层数（0–8）。"));
        }
        if self.mode.portable() {
            let path = validate_rel_path(&self.entrypoint)?;
            if path == "." || !path.to_ascii_lowercase().ends_with(".exe") {
                return Err(invalid(
                    "绿色程序需要填写解压后的相对 EXE 启动路径，例如 bin/App.exe。",
                ));
            }
        }
        for path in &self.keep_paths {
            if validate_rel_path(path)? == "." {
                return Err(invalid("保留目录不可设置为整个应用目录。"));
            }
        }
        for version in [&self.minimum_version, &self.recommended_version]
            .into_iter()
            .flatten()
        {
            parse_release_version(version)
                .ok_or_else(|| invalid(format!("版本策略需要标准 SemVer 版本，例如 1.2.3：{version}")))?;
        }
        Ok(())
    }
}

/// Bounded wildcard matcher; no regex backtracking or executable expressions.
pub fn filename_matches(pattern: &str, filename: &str) -> bool {
    let p: Vec<_> = pattern.to_lowercase().chars().collect();
    let n: Vec<_> = filename.to_lowercase().chars().collect();
    if p.len() > 255 || n.len() > 255 {
        return false;
    }
    let mut previous = vec![false; n.len() + 1];
    previous[0] = true;
    for c in p {
        let mut next = vec![false; n.len() + 1];
        next[0] = c == '*' && previous[0];
        for j in 1..=n.len() {
            next[j] = if c == '*' {
                previous[j] || next[j - 1]
            } else {
                previous[j - 1] && (c == '?' || c == n[j - 1])
            };
        }
        previous = next;
    }
    previous[n.len()]
}

pub fn suggest_asset_pattern(name: &str, tag: &str) -> String {
    if !tag.is_empty() && name.contains(tag) {
        return name.replace(tag, "*");
    }
    let bare = tag.trim_start_matches(['v', 'V']);
    if !bare.is_empty() && name.contains(bare) {
        return name.replace(bare, "*");
    }
    name.to_owned()
}

/// Filename hints are safeguards, not binary inspection. Unknown targets remain an
/// explicit user decision; a later change of known OS/architecture is never silent.
pub fn asset_target(name: &str) -> (Option<&'static str>, Option<&'static str>) {
    let lower = name.to_ascii_lowercase();
    let tokens: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let has = |values: &[&str]| values.iter().any(|value| tokens.contains(value));
    let os = if has(&["windows", "win", "win32", "win64", "mingw"]) {
        Some("Windows")
    } else if has(&["linux", "ubuntu", "debian"]) {
        Some("Linux")
    } else if has(&["darwin", "macos", "mac", "osx"]) {
        Some("macOS")
    } else {
        None
    };
    let arch = if has(&["arm64", "aarch64"]) {
        Some("ARM64")
    } else if has(&["x64", "amd64", "win64"]) || lower.contains("x86_64") || lower.contains("x86-64") {
        Some("x64")
    } else if has(&["x86", "i686", "i386", "win32"]) {
        Some("x86")
    } else if has(&["armv7", "armv7l"]) {
        Some("ARMv7")
    } else {
        None
    };
    (os, arch)
}

fn parse_release_version(value: &str) -> Option<semver::Version> {
    semver::Version::parse(value.trim().trim_start_matches(['v', 'V'])).ok()
}

pub fn release_meets_minimum(tag: &str, minimum: Option<&str>) -> bool {
    let Some(minimum) = minimum else {
        return true;
    };
    match (parse_release_version(tag), parse_release_version(minimum)) {
        (Some(actual), Some(minimum)) => actual >= minimum,
        _ => false,
    }
}

pub fn select_asset<'a>(
    recipe: &GithubRecipe,
    release: &'a GithubRelease,
) -> Result<&'a GithubAsset, CoreError> {
    recipe.validate()?;
    release.validate(recipe.channel)?;
    if !release_meets_minimum(&release.tag_name, recipe.minimum_version.as_deref()) {
        return Err(invalid(format!(
            "当前 Release {} 低于团队规定的最低版本 {}，禁止安装或更新。",
            release.tag_name,
            recipe.minimum_version.as_deref().unwrap_or_default()
        )));
    }
    let matches: Vec<_> = release
        .assets
        .iter()
        .filter(|asset| filename_matches(&recipe.asset_pattern, &asset.name))
        .collect();
    let [asset] = matches.as_slice() else {
        return Err(invalid(format!(
            "资产规则「{}」匹配到 {} 个文件；必须恰好匹配 1 个，请细化系统、架构或安装格式。",
            recipe.asset_pattern,
            matches.len()
        )));
    };
    asset.validate(&recipe.repository)?;
    let (os, arch) = asset_target(&asset.name);
    if os.is_some_and(|os| os != "Windows") {
        return Err(invalid(
            "所选资产标注为非 Windows 平台，不能在当前 Windows 安装流程中使用。",
        ));
    }
    if cfg!(target_arch = "x86_64") && matches!(arch, Some("ARM64" | "ARMv7")) {
        return Err(invalid(
            "所选资产为 ARM 架构，与当前 x64 程序环境不一致；请明确选择适用安装包。",
        ));
    }
    if !recipe.mode.accepts(&asset.name) {
        return Err(invalid("文件扩展名与选定安装方式不一致。"));
    }
    if asset.sha256().is_none() {
        return Err(invalid(
            "此资产缺少 GitHub SHA-256 摘要，无法安全接入自动版本管理；不会跳过校验。",
        ));
    }
    Ok(asset)
}

pub fn release_manifest(recipe: &GithubRecipe, release: &GithubRelease) -> Result<AppManifest, CoreError> {
    let asset = select_asset(recipe, release)?;
    let format = match recipe.mode {
        GithubInstallMode::PortableZip => ArtifactFormat::Zip,
        GithubInstallMode::StandaloneExe => ArtifactFormat::RawExe,
        GithubInstallMode::ExeInstaller => ArtifactFormat::Exe,
        GithubInstallMode::MsiInstaller => ArtifactFormat::Msi,
    };
    let artifact = Artifact {
        url: asset.browser_download_url.clone(),
        format,
        size: asset.size,
        uncompressed_size: None,
        sha256: asset.sha256().ok_or_else(|| invalid("缺少资产摘要"))?,
    };
    let id = recipe.repository.id();
    let manifest = if recipe.mode.portable() {
        AppManifest::Portable(PortableManifest {
            schema_version: 1,
            id: id.clone(),
            name: recipe.name.clone(),
            default_subdir: format!("GitHub/{id}"),
            allow_custom_dir: true,
            entrypoint: recipe.entrypoint.clone(),
            default_args: vec![],
            env: BTreeMap::new(),
            keep_paths: recipe.keep_paths.clone(),
            category: Some("GitHub".into()),
            summary: Some(format!(
                "{} · {}",
                recipe.repository.slug(),
                recipe.channel.label()
            )),
            tags: vec!["github".into(), recipe.repository.repo.clone()],
            create_desktop_shortcut: false,
            create_start_menu_shortcut: false,
            releases: vec![PortableRelease {
                version: release.tag_name.clone(),
                published_at: release.published_at.ok_or_else(|| invalid("缺少发布时间"))?,
                release_notes: release.body.clone().unwrap_or_default(),
                artifact,
                strip_components: recipe.strip_components,
            }],
        })
    } else {
        // No guessed silent switches, scripts, hooks, detection commands, or release-body execution.
        AppManifest::Installer(InstallerManifest {
            schema_version: 1,
            id,
            name: recipe.name.clone(),
            version: release.tag_name.clone(),
            allow_custom_dir: false,
            requires_elevation: true,
            detect: None,
            install: NativeInstallSpec {
                artifact,
                args: vec![],
                success_exit_codes: vec![0, 3010],
            },
        })
    };
    manifest.validate()?;
    Ok(manifest)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubSubscription {
    pub recipe: GithubRecipe,
    pub release: GithubRelease,
    #[serde(default)]
    pub etag: Option<String>,
    pub checked_at: DateTime<Utc>,
    #[serde(default)]
    pub error: Option<String>,
    /// Prior accepted tags permit chronological comparison for non-SemVer projects.
    #[serde(default)]
    pub known_tags: BTreeMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub paused: bool,
}
impl GithubSubscription {
    pub fn id(&self) -> String {
        self.recipe.repository.id()
    }
    pub fn has_update(&self, installed: &str) -> bool {
        if self.paused || self.error.is_some() || installed == self.release.tag_name {
            return false;
        }
        let parse = |tag: &str| semver::Version::parse(tag.trim_start_matches(['v', 'V'])).ok();
        if let (Some(current), Some(next)) = (parse(installed), parse(&self.release.tag_name)) {
            return next.cmp_precedence(&current).is_gt();
        }
        self.known_tags
            .get(installed)
            .zip(self.release.published_at.as_ref())
            .is_some_and(|(old, new)| new > old)
    }
    pub fn catalog_entry(&self) -> CatalogAppEntry {
        CatalogAppEntry {
            summary: CatalogAppSummary {
                id: self.id(),
                name: self.recipe.name.clone(),
                kind: if self.recipe.mode.portable() {
                    AppKind::Portable
                } else {
                    AppKind::Installer
                },
                category: "GitHub".into(),
                latest_version: self.release.tag_name.clone(),
                summary: format!(
                    "{} · {}",
                    self.recipe.repository.slug(),
                    self.recipe.channel.label()
                ),
                icon: None,
                manifest: format!("github/{}/manifest.json", self.id()),
                manifest_sha256: None,
                tags: vec!["github".into(), self.recipe.repository.repo.clone()],
            },
            source_id: GITHUB_SOURCE.into(),
            source_name: "GitHub Releases".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GithubSnapshot {
    #[serde(skip)]
    pub load_error: Option<String>,
    #[serde(default)]
    pub subscriptions: Vec<GithubSubscription>,
}
impl GithubSnapshot {
    pub fn find(&self, id: &str) -> Option<&GithubSubscription> {
        self.subscriptions.iter().find(|item| item.id() == id)
    }
    pub fn manifest(&self, id: &str) -> Result<Option<AppManifest>, CoreError> {
        self.find(id)
            .map(|item| release_manifest(&item.recipe, &item.release))
            .transpose()
    }
    pub fn merge_into(&self, apps: &mut Vec<CatalogAppEntry>, manifests: &mut BTreeMap<String, AppManifest>) {
        for sub in &self.subscriptions {
            // Reserve the subscription's identity; never silently mix another source's package.
            let id = sub.id();
            apps.retain(|app| app.summary.id != id);
            manifests.remove(&id);
            apps.push(sub.catalog_entry());
            if sub.error.is_none()
                && let Ok(manifest) = release_manifest(&sub.recipe, &sub.release)
            {
                manifests.insert(id, manifest);
            }
        }
    }
}
