//! Stateless, read-only WebDAV access to the authenticated Suyori library.
//! The bridge never handles media bytes or stores account credentials.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod client;
mod files;
mod handlers;
mod properties;
mod relay;
mod xml;

use axum::Router;
use std::time::Duration;
use suyori_plugin_sdk::{SecretString, read_secret_file};
use thiserror::Error;

/// Deployment settings. Client credentials are always per request.
#[derive(Clone)]
pub struct WebdavBridgeConfig {
    /// HTTPS Public API origin. Plain HTTP is limited to numeric loopback.
    pub core_api_url: String,
    /// Optional authorized `/media/` relay base URL (defaults to `{core_api_url}/media/`).
    pub media_relay_url: Option<String>,
    /// Optional PEM CA bundle to trust instead of public roots.
    pub core_ca: Option<SecretString>,
    /// Per-RPC deadline.
    pub request_timeout: Duration,
}

impl Default for WebdavBridgeConfig {
    fn default() -> Self {
        Self {
            core_api_url: "http://127.0.0.1:8080".into(),
            media_relay_url: None,
            core_ca: None,
            request_timeout: Duration::from_secs(15),
        }
    }
}

/// Invalid startup configuration. These errors never contain credentials.
#[derive(Debug, Error)]
pub enum BridgeError {
    /// Invalid or unsafe upstream endpoint.
    #[error("SUYORI_CORE_API_URL must be an HTTPS origin or numeric loopback HTTP origin")]
    Endpoint,
    /// Invalid or unsafe authorized `/media/` relay URL.
    #[error("SUYORI_MEDIA_RELAY_URL must be an HTTPS or numeric loopback HTTP /media/ relay URL")]
    RelayUrl,
    /// The configured CA file could not be loaded or parsed.
    #[error("invalid HTTPS trust configuration")]
    Trust,
    /// Invalid deadline.
    #[error("SUYORI_CORE_TIMEOUT_SECS must be between 1 and 300")]
    Deadline,
    /// Shared credentials are forbidden.
    #[error(
        "remove SUYORI_API_TOKEN_FILE and SUYORI_DEFAULT_PROFILE_ID and use per-request authentication"
    )]
    SharedCredentials,
}

impl WebdavBridgeConfig {
    /// Read the upstream endpoint, optional file URI for the trust anchor,
    /// and RPC deadline. Never accept a shared identity.
    pub fn from_env() -> Result<Self, BridgeError> {
        if ["SUYORI_API_TOKEN_FILE", "SUYORI_DEFAULT_PROFILE_ID"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return Err(BridgeError::SharedCredentials);
        }
        let mut cfg = Self::default();
        if let Some(value) = std::env::var_os("SUYORI_CORE_API_URL") {
            cfg.core_api_url = value.into_string().map_err(|_| BridgeError::Endpoint)?;
        }
        if let Some(value) = std::env::var_os("SUYORI_MEDIA_RELAY_URL") {
            let raw = value.into_string().map_err(|_| BridgeError::RelayUrl)?;
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                cfg.media_relay_url = Some(trimmed.to_owned());
            }
        }
        if let Some(value) = std::env::var_os("SUYORI_CORE_CA_FILE") {
            let uri = value
                .to_str()
                .filter(|s| s.starts_with("file:///"))
                .ok_or(BridgeError::Trust)?;
            cfg.core_ca = Some(read_secret_file(uri).map_err(|_| BridgeError::Trust)?);
        }
        if let Some(value) = std::env::var_os("SUYORI_CORE_TIMEOUT_SECS") {
            let secs = value
                .to_str()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|s| (1..=300).contains(s))
                .ok_or(BridgeError::Deadline)?;
            cfg.request_timeout = Duration::from_secs(secs);
        }
        Ok(cfg)
    }
}

/// Build a bridge that authenticates each request against the Public API.
pub fn build_router(config: WebdavBridgeConfig) -> Result<Router, BridgeError> {
    Ok(handlers::router(client::Api::connect(config)?))
}
