use super::{GithubAsset, GithubChannel, GithubRelease, GithubRepository, invalid};
use crate::CoreError;
use chrono::Utc;
use reqwest::header::{ACCEPT, AUTHORIZATION, ETAG, HeaderValue, IF_NONE_MATCH, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::sync::Mutex;

pub(super) struct GithubClient {
    client: Client,
    gate: Mutex<()>,
    retry_at: AtomicI64,
}
pub(super) enum ReleaseResponse {
    Unchanged,
    Release(GithubRelease, Option<String>),
}
impl GithubClient {
    pub fn new() -> Result<Self, CoreError> {
        let client = Client::builder().https_only(true)
            .user_agent(concat!("Drydock/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(25))
            // Repository transfers require a new explicit subscription, not a silent trust change.
            .redirect(reqwest::redirect::Policy::none())
            .build().map_err(|error| invalid(format!("GitHub 网络初始化失败：{error}")))?;
        Ok(Self {
            client,
            gate: Mutex::new(()),
            retry_at: AtomicI64::new(0),
        })
    }
    async fn request(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, CoreError> {
        let _guard = self.gate.lock().await;
        let retry_at = self.retry_at.load(Ordering::Relaxed);
        if retry_at > Utc::now().timestamp() {
            return Err(invalid(format!(
                "GitHub 请求限流，请在 {} 秒后重试。",
                retry_at - Utc::now().timestamp()
            )));
        }
        let mut request = self
            .client
            .get(format!("https://api.github.com{path}"))
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        // Optional process-only credential: never persisted, logged, or sent to download/CDN hosts.
        if let Ok(token) = std::env::var("DRYDOCK_GITHUB_TOKEN")
            && !token.trim().is_empty()
        {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", token.trim()))
                .map_err(|_| invalid("DRYDOCK_GITHUB_TOKEN 格式无效"))?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        let mut response = request
            .send()
            .await
            .map_err(|error| invalid(format!("无法连接 GitHub API：{error}")))?;
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
            let seconds = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(60)
                .max(1);
            let reset = response
                .headers()
                .get("x-ratelimit-reset")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            let retry = reset.max(Utc::now().timestamp().saturating_add(seconds));
            self.retry_at.store(retry, Ordering::Relaxed);
            return Err(invalid(format!(
                "GitHub 拒绝请求或额度已用尽（HTTP {}），约 {} 秒后重试。可用 DRYDOCK_GITHUB_TOKEN 环境变量提供只读凭据。",
                status.as_u16(),
                retry.saturating_sub(Utc::now().timestamp())
            )));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(invalid(
                "项目不存在、没有符合条件的 Release，或该项目非公开。请检查 owner/repository。",
            ));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(invalid("GitHub 令牌无效或已过期；请检查 DRYDOCK_GITHUB_TOKEN。"));
        }
        if status.is_redirection() {
            return Err(invalid(
                "GitHub 项目已重命名或转移；请核对新所有者后重新添加，不会自动改变可信项目。",
            ));
        }
        if !status.is_success() {
            return Err(invalid(format!(
                "GitHub API 返回 HTTP {}；已保留上次可用记录。",
                status.as_u16()
            )));
        }
        const MAX_BODY: usize = 4 * 1024 * 1024;
        if response.content_length().is_some_and(|len| len > MAX_BODY as u64) {
            return Err(invalid("GitHub Release 响应过大，已停止解析。"));
        }
        let next_etag = response
            .headers()
            .get(ETAG)
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| invalid(format!("读取 GitHub 响应失败：{error}")))?
        {
            if body.len().saturating_add(chunk.len()) > MAX_BODY {
                return Err(invalid("GitHub Release 响应超过大小限制。"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Some((body, next_etag)))
    }
    pub async fn fetch_tag(
        &self,
        repository: &GithubRepository,
        tag: &str,
        channel: GithubChannel,
    ) -> Result<GithubRelease, CoreError> {
        repository.validate()?;
        if tag.trim().is_empty()
            || tag.len() > 200
            || tag.chars().any(|c| c.is_control() || c == '/' || c == '\\')
        {
            return Err(invalid("指定的 GitHub Release 标签无效。"));
        }
        let mut url = reqwest::Url::parse("https://api.github.com")
            .map_err(|error| invalid(format!("GitHub API 地址无效：{error}")))?;
        url.path_segments_mut()
            .map_err(|_| invalid("无法构造 GitHub API 路径"))?
            .push("repos")
            .push(&repository.owner)
            .push(&repository.repo)
            .push("releases")
            .push("tags")
            .push(tag);
        let Some((bytes, _)) = self.request(url.path(), None).await? else {
            return Err(invalid("读取指定 Release 返回了空结果。"));
        };
        let release: GithubRelease = serde_json::from_slice(&bytes)?;
        release.validate(channel)?;
        if release.assets.len() >= 100 {
            return Err(invalid(
                "指定 Release 资产过多，请先通过普通 Release 检查确认资产列表。",
            ));
        }
        Ok(release)
    }

    pub async fn fetch(
        &self,
        repository: &GithubRepository,
        channel: GithubChannel,
        etag: Option<&str>,
    ) -> Result<ReleaseResponse, CoreError> {
        repository.validate()?;
        let prefix = format!("/repos/{}", repository.slug());
        let path = match channel {
            GithubChannel::Stable => format!("{prefix}/releases/latest"),
            GithubChannel::Preview => format!("{prefix}/releases?per_page=100"),
        };
        let Some((bytes, etag)) = self.request(&path, etag).await? else {
            return Ok(ReleaseResponse::Unchanged);
        };
        let mut release: GithubRelease = if channel == GithubChannel::Stable {
            serde_json::from_slice(&bytes)?
        } else {
            let list: Vec<GithubRelease> = serde_json::from_slice(&bytes)?;
            list.into_iter()
                .filter(|r| !r.draft && r.published_at.is_some())
                .max_by_key(|r| r.published_at)
                .ok_or_else(|| invalid("最近 100 项中没有已发布的 Release。"))?
        };
        release.validate(channel)?;
        // A long embedded asset list may be truncated. Fetch explicitly paginated assets.
        if release.assets.len() >= 100 {
            let mut assets = Vec::new();
            for page in 1..=10 {
                let path = format!("{prefix}/releases/{}/assets?per_page=100&page={page}", release.id);
                let Some((bytes, _)) = self.request(&path, None).await? else {
                    return Err(invalid("资产分页响应异常"));
                };
                let part: Vec<GithubAsset> = serde_json::from_slice(&bytes)?;
                let last = part.len() < 100;
                assets.extend(part);
                if last {
                    break;
                }
                if page == 10 {
                    return Err(invalid(
                        "此 Release 超过 1000 个资产，请使用项目提供的专用分发渠道。",
                    ));
                }
            }
            release.assets = assets;
        }
        if let Some(body) = &mut release.body {
            *body = body.chars().take(12_000).collect();
        }
        Ok(ReleaseResponse::Release(release, etag))
    }
}
