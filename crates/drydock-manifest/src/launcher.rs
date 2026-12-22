use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::app::ArtifactFormat;
use crate::error::ManifestError;
use crate::path::validate_sha256_hex;
use crate::signature::verify_and_parse_json;
use crate::{CURRENT_SCHEMA_VERSION, MAX_MANIFEST_BYTES};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedArtifact {
    pub url: String,
    pub format: ArtifactFormat,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformBundle {
    pub launcher: SignedArtifact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper: Option<SignedArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRelease {
    pub version: Version,
    pub published_at: DateTime<Utc>,
    #[serde(default)]
    pub mandatory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_supported_version: Option<Version>,
    #[serde(default)]
    pub release_notes: String,
    pub platforms: BTreeMap<String, PlatformBundle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherManifest {
    pub schema_version: u32,
    pub channels: BTreeMap<String, ChannelRelease>,
}

impl LauncherManifest {
    /// Parses `launcher.json` ONLY after verifying its detached Ed25519 signature.
    pub fn from_signed_json_bytes(
        bytes: &[u8],
        sig_b64: &str,
        public_key: &[u8; 32],
    ) -> Result<Self, ManifestError> {
        let manifest: Self = verify_and_parse_json(bytes, sig_b64, public_key)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parses unsigned `launcher.json` (used only by local packaging tools or dev tests).
    pub fn from_json_bytes_unverified(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                actual: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let manifest: Self = serde_json::from_slice(bytes)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version == 0 || self.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: self.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
        for channel in self.channels.values() {
            for bundle in channel.platforms.values() {
                validate_sha256_hex(&bundle.launcher.sha256)?;
                if let Some(helper) = &bundle.helper {
                    validate_sha256_hex(&helper.sha256)?;
                }
            }
        }
        Ok(())
    }

    pub fn release_for(&self, channel: &str) -> Option<&ChannelRelease> {
        self.channels.get(channel)
    }
}
