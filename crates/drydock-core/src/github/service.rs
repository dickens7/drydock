use super::client::{GithubClient, ReleaseResponse};
use super::{
    GithubChannel, GithubRecipe, GithubRelease, GithubRepository, GithubSnapshot, GithubSubscription,
    invalid, release_manifest, select_asset,
};
use crate::{CoreError, state_store::write_atomic};
use chrono::Utc;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use tokio::sync::Mutex;

pub struct GithubService {
    path: PathBuf,
    state: StdMutex<GithubSnapshot>,
    operations: Mutex<()>,
    client: GithubClient,
}
impl GithubService {
    pub fn open(data_dir: &Path) -> Result<Self, CoreError> {
        let path = data_dir.join("github-subscriptions.json");
        let state = match (|| -> Result<GithubSnapshot, CoreError> {
            let state: GithubSnapshot = if path.exists() {
                if std::fs::metadata(&path)?.len() > 16 * 1024 * 1024 {
                    return Err(invalid("GitHub 订阅缓存超过 16 MiB，拒绝读取。"));
                }
                serde_json::from_slice(&std::fs::read(&path)?)?
            } else {
                GithubSnapshot::default()
            };
            if state.subscriptions.len() > 100 {
                return Err(invalid("GitHub 订阅超过 100 个，请减少订阅。"));
            }
            let mut seen = std::collections::BTreeSet::new();
            for sub in &state.subscriptions {
                sub.recipe.validate()?;
                release_manifest(&sub.recipe, &sub.release)?;
                if !seen.insert(sub.id()) {
                    return Err(invalid("GitHub 订阅 ID 重复。"));
                }
            }
            Ok(state)
        })() {
            Ok(state) => state,
            Err(error) => {
                let message = format!(
                    "GitHub 订阅文件读取失败：{error}。文件 {} 已原样保留，本次禁用订阅写入；其他应用仍可使用。修复该文件后重启。",
                    path.display()
                );
                tracing::error!(path = %path.display(), %error, "GitHub cache unavailable; entering read-only recovery");
                GithubSnapshot {
                    load_error: Some(message),
                    ..GithubSnapshot::default()
                }
            }
        };
        Ok(Self {
            path,
            state: StdMutex::new(state),
            operations: Mutex::new(()),
            client: GithubClient::new()?,
        })
    }
    pub fn snapshot(&self) -> GithubSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn commit(&self, next: GithubSnapshot) -> Result<(), CoreError> {
        if let Some(error) = self.snapshot().load_error {
            return Err(invalid(error));
        }
        let bytes = serde_json::to_vec_pretty(&next)?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(invalid("GitHub 订阅缓存已满，未覆盖原记录。"));
        }
        write_atomic(&self.path, &bytes)?;
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }
    pub async fn inspect(&self, input: &str, channel: GithubChannel) -> Result<GithubRelease, CoreError> {
        let repository = GithubRepository::parse(input)?;
        match self.client.fetch(&repository, channel, None).await? {
            ReleaseResponse::Release(release, _) => Ok(release),
            ReleaseResponse::Unchanged => Err(invalid("首次读取 Release 返回了空结果，请重试。")),
        }
    }
    pub async fn inspect_tag(
        &self,
        input: &str,
        tag: &str,
        channel: GithubChannel,
    ) -> Result<GithubRelease, CoreError> {
        let repository = GithubRepository::parse(input)?;
        self.client.fetch_tag(&repository, tag, channel).await
    }

    pub async fn subscribe(&self, recipe: GithubRecipe, release: GithubRelease) -> Result<String, CoreError> {
        let _guard = self.operations.lock().await;
        release_manifest(&recipe, &release)?;
        let mut next = self.snapshot();
        let id = recipe.repository.id();
        let existing = next.find(&id).cloned();
        if existing.is_none() && next.subscriptions.len() >= 100 {
            return Err(invalid("最多订阅 100 个项目。"));
        }
        let mut known_tags = existing.map(|item| item.known_tags).unwrap_or_default();
        if let Some(date) = release.published_at {
            known_tags.insert(release.tag_name.clone(), date);
        }
        next.subscriptions.retain(|item| item.id() != id);
        next.subscriptions.push(GithubSubscription {
            recipe,
            release,
            etag: None,
            checked_at: Utc::now(),
            error: None,
            known_tags,
            paused: false,
        });
        self.commit(next)?;
        Ok(id)
    }
    pub async fn set_paused(&self, id: &str, paused: bool) -> Result<(), CoreError> {
        let _guard = self.operations.lock().await;
        let mut next = self.snapshot();
        let item = next
            .subscriptions
            .iter_mut()
            .find(|item| item.id() == id)
            .ok_or_else(|| invalid("订阅不存在"))?;
        item.paused = paused;
        self.commit(next)
    }
    pub async fn remove(&self, id: &str) -> Result<(), CoreError> {
        let _guard = self.operations.lock().await;
        let mut next = self.snapshot();
        next.subscriptions.retain(|item| item.id() != id);
        self.commit(next)
    }
    pub async fn refresh(&self, force: bool) -> Result<(), CoreError> {
        let _guard = self.operations.lock().await;
        let mut next = self.snapshot();
        let mut changed = false;
        for item in &mut next.subscriptions {
            let age = Utc::now().signed_duration_since(item.checked_at).num_seconds();
            if item.paused || age < if force { 60 } else { 3600 } {
                continue;
            }
            changed = true;
            let result = if let Some(tag) = item.recipe.recommended_version.as_deref() {
                self.client
                    .fetch_tag(&item.recipe.repository, tag, item.recipe.channel)
                    .await
                    .map(|release| ReleaseResponse::Release(release, None))
            } else {
                self.client
                    .fetch(&item.recipe.repository, item.recipe.channel, item.etag.as_deref())
                    .await
            };
            item.checked_at = Utc::now();
            match result {
                Ok(ReleaseResponse::Unchanged) => { /* Keep unresolved-asset errors until metadata changes. */
                }
                Ok(ReleaseResponse::Release(release, etag)) => {
                    let valid = accept_refresh(item, &release);
                    match valid {
                        Ok(()) => {
                            if let Some(date) = item.release.published_at {
                                item.known_tags.insert(item.release.tag_name.clone(), date);
                            }
                            if let Some(date) = release.published_at {
                                item.known_tags.insert(release.tag_name.clone(), date);
                            }
                            while item.known_tags.len() > 128 {
                                let oldest = item
                                    .known_tags
                                    .iter()
                                    .min_by_key(|(_, date)| **date)
                                    .map(|(tag, _)| tag.clone());
                                if let Some(tag) = oldest {
                                    item.known_tags.remove(&tag);
                                } else {
                                    break;
                                }
                            }
                            item.release = release;
                            item.etag = etag;
                            item.error = None;
                        }
                        Err(error) => {
                            item.etag = None;
                            item.error = Some(error.to_string());
                        }
                    }
                }
                Err(error) => {
                    item.etag = None;
                    item.error = Some(error.to_string());
                }
            }
        }
        if changed {
            self.commit(next)?;
        }
        Ok(())
    }
}

pub(super) fn accept_refresh(item: &GithubSubscription, release: &GithubRelease) -> Result<(), CoreError> {
    let next = select_asset(&item.recipe, release)?;
    let previous = select_asset(&item.recipe, &item.release)?;
    if super::asset_target(&previous.name) != super::asset_target(&next.name) {
        return Err(invalid(
            "新版本的系统或架构标记发生变化，请人工核对并更新资产规则；不会自动切换安装包类型。",
        ));
    }
    if item.release.tag_name == release.tag_name
        && (previous.id != next.id || previous.sha256() != next.sha256() || previous.size != next.size)
    {
        return Err(invalid(
            "同一版本标签的资产已被替换，请重新读取并人工核对；不会静默覆盖已信任的安装包。",
        ));
    }
    if release.published_at < item.release.published_at && release.id != item.release.id {
        return Err(invalid(
            "上游 latest 指向更早的 Release，已保留当前版本；需要重新核对后再切换。",
        ));
    }
    release_manifest(&item.recipe, release)?;
    Ok(())
}
