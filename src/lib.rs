//! Stateless read-only RFC 4918 WebDAV HTTP bridge for Suyori.
//!
//! Consumes **only** `suyori-contracts` Public ConnectRPC API (`suyori.api.v1.*`)
//! with zero PostgreSQL dependencies and issues HTTP `307 Temporary Redirect`
//! directly to resolved stream URLs without proxying media bytes.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod client;
pub mod handlers;
pub mod xml;

use std::time::Duration;

use axum::Router;
use suyori_plugin_sdk::{SdkError, SecretString, read_secret_file};
use thiserror::Error;

pub use client::SuyoriPublicClient;
pub use handlers::build_app;

/// Default Suyori core Public ConnectRPC API URL.
pub const DEFAULT_CORE_API_URL: &str = "http://127.0.0.1:8080";

/// Default profile ID used when querying Suyori core over ConnectRPC.
pub const DEFAULT_PROFILE_ID: &str = "default";

/// Default upstream ConnectRPC timeout in seconds.
pub const DEFAULT_CORE_TIMEOUT_SECS: u64 = 15;

/// Errors returned while loading configuration or initializing the WebDAV bridge.
#[derive(Debug, Error)]
pub enum BridgeError {
    /// Failed reading a `file://` authentication secret.
    #[error("secret load error: {0}")]
    Secret(#[from] SdkError),

    /// Invalid configuration value.
    #[error("invalid configuration: {0}")]
    Config(String),
}

/// Runtime configuration for `suyori-bridge-webdav`.
#[derive(Debug, Clone)]
pub struct WebdavBridgeConfig {
    /// Base URL of Suyori core's Public ConnectRPC API (`SUYORI_CORE_API_URL`).
    pub core_api_url: String,
    /// Profile ID passed to Suyori `MediaService` and `PlaybackService` (`SUYORI_DEFAULT_PROFILE_ID`).
    pub profile_id: String,
    /// Optional default bearer token loaded strictly from a `file://` path.
    pub bearer_token: Option<SecretString>,
    /// Upstream ConnectRPC call timeout.
    pub request_timeout: Duration,
}

impl Default for WebdavBridgeConfig {
    fn default() -> Self {
        Self {
            core_api_url: DEFAULT_CORE_API_URL.to_owned(),
            profile_id: DEFAULT_PROFILE_ID.to_owned(),
            bearer_token: None,
            request_timeout: Duration::from_secs(DEFAULT_CORE_TIMEOUT_SECS),
        }
    }
}

impl WebdavBridgeConfig {
    /// Load configuration from environment variables.
    ///
    /// Optional service tokens are loaded exclusively from `file://` paths via
    /// [`suyori_plugin_sdk::read_secret_file`].
    pub fn from_env() -> Result<Self, BridgeError> {
        let mut cfg = Self::default();

        if let Ok(url) = std::env::var("SUYORI_CORE_API_URL") {
            let trimmed = url.trim().trim_end_matches('/');
            client::parse_base_uri(trimmed)?;
            cfg.core_api_url = trimmed.to_owned();
        }

        if let Ok(profile) = std::env::var("SUYORI_DEFAULT_PROFILE_ID") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                cfg.profile_id = trimmed.to_owned();
            }
        }

        if let Ok(raw_timeout) = std::env::var("SUYORI_CORE_TIMEOUT_SECS") {
            let secs: u64 = raw_timeout.trim().parse().map_err(|_| {
                BridgeError::Config("SUYORI_CORE_TIMEOUT_SECS must be a positive integer".into())
            })?;
            if secs == 0 {
                return Err(BridgeError::Config(
                    "SUYORI_CORE_TIMEOUT_SECS must be at least 1".into(),
                ));
            }
            cfg.request_timeout = Duration::from_secs(secs);
        }

        if let Ok(token_uri) = std::env::var("SUYORI_API_TOKEN_FILE") {
            if !token_uri.starts_with("file://") {
                return Err(BridgeError::Config(
                    "SUYORI_API_TOKEN_FILE must be a file:// secret path".into(),
                ));
            }
            cfg.bearer_token = Some(read_secret_file(&token_uri)?);
        }

        Ok(cfg)
    }
}

/// Build an [`axum::Router`] connected to Suyori core over plaintext HTTP ConnectRPC.
pub fn build_router(config: WebdavBridgeConfig) -> Result<Router, BridgeError> {
    let client = SuyoriPublicClient::connect_plaintext(
        &config.core_api_url,
        config.bearer_token.as_ref(),
        config.request_timeout,
    )?;
    Ok(build_app(client, config))
}
