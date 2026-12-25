use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::StatusCode;
use reqwest::header::RANGE;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use drydock_manifest::validate_rel_path;

use crate::error::TransportError;
use crate::{CancelFlag, DownloadProgress, ProgressCallback, Transport};

pub struct HttpTransport {
    id: String,
    base_url: String,
    client: reqwest::Client,
    github_only: bool,
}

impl HttpTransport {
    pub fn new(id: String, base_url: String) -> Result<Self, TransportError> {
        let client = reqwest::Client::builder()
            .user_agent(format!("Drydock/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()?;
        Ok(Self {
            id,
            base_url: base_url.trim_end_matches('/').to_owned(),
            client,
            github_only: false,
        })
    }

    /// Public GitHub downloads never receive API credentials, and redirects stay
    /// within GitHub's release delivery hosts over HTTPS.
    pub fn github(id: String) -> Result<Self, TransportError> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .user_agent(format!("Drydock/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(3600))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                let allowed = matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                            | "github-releases.githubusercontent.com"
                    )
                );
                if attempt.previous().len() >= 5
                    || url.scheme() != "https"
                    || url.port().is_some()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || !allowed
                {
                    attempt.error("GitHub release redirect is outside the trusted HTTPS delivery hosts")
                } else {
                    attempt.follow()
                }
            }))
            .build()?;
        Ok(Self {
            id,
            base_url: "https://github.com".into(),
            client,
            github_only: true,
        })
    }

    fn resolve_url(&self, rel_or_abs: &str) -> Result<String, TransportError> {
        if self.github_only {
            let valid = reqwest::Url::parse(rel_or_abs).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host_str() == Some("github.com")
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path().contains("/releases/download/")
            });
            if !valid {
                return Err(TransportError::Unreachable {
                    source_id: self.id.clone(),
                    detail: "Only public GitHub HTTPS Release asset URLs are accepted".into(),
                });
            }
        }
        if rel_or_abs.starts_with("http://") || rel_or_abs.starts_with("https://") {
            return Ok(rel_or_abs.to_owned());
        }
        let clean = validate_rel_path(rel_or_abs)?;
        Ok(format!("{}/{clean}", self.base_url))
    }
}

#[async_trait]
impl Transport for HttpTransport {
    fn id(&self) -> &str {
        &self.id
    }

    async fn probe(&self) -> Result<(), TransportError> {
        let url = self.resolve_url("catalog.json")?;
        let resp = self
            .client
            .head(&url)
            .send()
            .await
            .map_err(|e| TransportError::Unreachable {
                source_id: self.id.clone(),
                detail: e.to_string(),
            })?;

        if resp.status().is_success() {
            return Ok(());
        }
        if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
            // Some static servers disallow HEAD; fall back to a 1-byte Range GET.
            let get_resp = self
                .client
                .get(&url)
                .header(RANGE, "bytes=0-0")
                .send()
                .await
                .map_err(|e| TransportError::Unreachable {
                    source_id: self.id.clone(),
                    detail: e.to_string(),
                })?;
            if get_resp.status().is_success() {
                return Ok(());
            }
        }
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(TransportError::NotFound {
                source_id: self.id.clone(),
                path: "catalog.json".to_owned(),
            });
        }
        Err(TransportError::Unreachable {
            source_id: self.id.clone(),
            detail: format!("HTTP status {}", resp.status()),
        })
    }

    async fn read_bytes(&self, rel_path: &str, max_bytes: usize) -> Result<Vec<u8>, TransportError> {
        let url = self.resolve_url(rel_path)?;
        let resp = self.client.get(&url).send().await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(TransportError::NotFound {
                source_id: self.id.clone(),
                path: rel_path.to_owned(),
            });
        }
        let resp = resp.error_for_status()?;
        if let Some(len) = resp.content_length()
            && len > max_bytes as u64
        {
            return Err(TransportError::TooLarge {
                path: rel_path.to_owned(),
                actual: usize::try_from(len).unwrap_or(usize::MAX),
                max: max_bytes,
            });
        }

        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(TransportError::TooLarge {
                    path: rel_path.to_owned(),
                    actual: buf.len().saturating_add(chunk.len()),
                    max: max_bytes,
                });
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }

    async fn download_to(
        &self,
        rel_path: &str,
        dest: &Path,
        resume_offset: u64,
        on_progress: Option<Arc<ProgressCallback>>,
        cancel: CancelFlag,
    ) -> Result<u64, TransportError> {
        let url = self.resolve_url(rel_path)?;
        let mut req = self.client.get(&url);
        if resume_offset > 0 {
            req = req.header(RANGE, format!("bytes={resume_offset}-"));
        }

        let resp = req.send().await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(TransportError::NotFound {
                source_id: self.id.clone(),
                path: rel_path.to_owned(),
            });
        }

        let is_partial = resp.status() == StatusCode::PARTIAL_CONTENT;
        let resp = resp.error_for_status()?;

        let content_len = resp.content_length();
        let (mut downloaded, total_bytes, truncate) = if is_partial && resume_offset > 0 {
            (
                resume_offset,
                content_len.map(|c| c.saturating_add(resume_offset)),
                false,
            )
        } else {
            (0, content_len, true)
        };

        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(truncate)
            .open(dest)
            .await?;
        if !truncate {
            file.seek(std::io::SeekFrom::Start(resume_offset)).await?;
        }

        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            let chunk = chunk_res?;
            file.write_all(&chunk).await?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if let Some(cb) = &on_progress {
                cb(DownloadProgress {
                    downloaded_bytes: downloaded,
                    total_bytes,
                });
            }
        }

        file.flush().await?;
        Ok(downloaded)
    }
}
