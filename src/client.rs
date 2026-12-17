//! Typed ConnectRPC Public API client wrapper (`suyori.api.v1.*`).
//!
//! Enforces ADR-0009: this WebDAV bridge communicates exclusively with `suyori-core`
//! over its Public ConnectRPC API and never accesses PostgreSQL directly.

use std::time::Duration;

use http::header::{AUTHORIZATION, HeaderValue};
use http::{HeaderMap, Uri};
use suyori_contracts::connectrpc::client::{
    ClientConfig, ClientTransport, HttpClient, ServiceTransport,
};
use suyori_contracts::connectrpc::{ConnectError, ConnectRpcService, Protocol, Router};
use suyori_contracts::suyori::api::v1::{
    GetMediaRequest, GetMediaResponse, MediaServiceClient, PlaybackServiceClient,
    ResolvePlaybackRequest, ResolvePlaybackResponse, SearchMediaRequest, SearchMediaResponse,
};
use suyori_plugin_sdk::SecretString;

use crate::BridgeError;

/// Typed ConnectRPC client for the Suyori Public API (`MediaService` and `PlaybackService`).
#[derive(Clone)]
pub struct SuyoriPublicClient<T> {
    transport: T,
    config: ClientConfig,
    media: MediaServiceClient<T>,
    playback: PlaybackServiceClient<T>,
}

impl SuyoriPublicClient<HttpClient> {
    /// Construct a plaintext HTTP ConnectRPC client targeting `core_api_url`.
    pub fn connect_plaintext(
        core_api_url: &str,
        bearer_token: Option<&SecretString>,
        timeout: Duration,
    ) -> Result<Self, BridgeError> {
        let base_uri = parse_base_uri(core_api_url)?;
        let config = ClientConfig::new(base_uri)
            .with_protocol(Protocol::Connect)
            .with_default_timeout(timeout);
        let client = Self::new(HttpClient::plaintext(), config);
        match bearer_token {
            Some(secret) => client.with_bearer_token(secret.expose()),
            None => Ok(client),
        }
    }
}

impl SuyoriPublicClient<ServiceTransport<ConnectRpcService<Router>>> {
    /// Construct an in-memory ConnectRPC client backed directly by a [`Router`].
    pub fn in_memory(router: Router) -> Result<Self, BridgeError> {
        let base_uri = parse_base_uri("http://localhost")?;
        let config = ClientConfig::new(base_uri).with_protocol(Protocol::Connect);
        let transport = ServiceTransport::new(ConnectRpcService::new(router));
        Ok(Self::new(transport, config))
    }
}

impl<T> SuyoriPublicClient<T>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    /// Create a [`SuyoriPublicClient`] from an arbitrary ConnectRPC transport and config.
    pub fn new(transport: T, config: ClientConfig) -> Self {
        Self {
            media: MediaServiceClient::new(transport.clone(), config.clone()),
            playback: PlaybackServiceClient::new(transport.clone(), config.clone()),
            transport,
            config,
        }
    }

    /// Return a cloned client configured with an `Authorization: Bearer <token>` header.
    ///
    /// The header value is marked sensitive and is never echoed in logs or errors.
    pub fn with_bearer_token(&self, token: &str) -> Result<Self, BridgeError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(BridgeError::Config(
                "bearer token must not be empty".to_owned(),
            ));
        }
        let mut header_value =
            HeaderValue::from_str(&format!("Bearer {trimmed}")).map_err(|_| {
                BridgeError::Config("authorization header contains invalid bytes".into())
            })?;
        header_value.set_sensitive(true);

        let mut headers: HeaderMap = self.config.default_headers().clone();
        headers.insert(AUTHORIZATION, header_value);
        let next_config = self.config.clone().with_default_headers(headers);
        Ok(Self::new(self.transport.clone(), next_config))
    }

    /// Call `suyori.api.v1.MediaService/SearchMedia`.
    pub async fn search_media(
        &self,
        request: SearchMediaRequest,
    ) -> Result<SearchMediaResponse, ConnectError> {
        let resp = self.media.search_media(request).await?;
        Ok(resp.into_view().to_owned_message())
    }

    /// Call `suyori.api.v1.MediaService/GetMedia`.
    pub async fn get_media(
        &self,
        request: GetMediaRequest,
    ) -> Result<GetMediaResponse, ConnectError> {
        let resp = self.media.get_media(request).await?;
        Ok(resp.into_view().to_owned_message())
    }

    /// Call `suyori.api.v1.PlaybackService/ResolvePlayback`.
    pub async fn resolve_playback(
        &self,
        request: ResolvePlaybackRequest,
    ) -> Result<ResolvePlaybackResponse, ConnectError> {
        let resp = self.playback.resolve_playback(request).await?;
        Ok(resp.into_view().to_owned_message())
    }
}

pub(crate) fn parse_base_uri(raw: &str) -> Result<Uri, BridgeError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let uri: Uri = trimmed
        .parse()
        .map_err(|err| BridgeError::Config(format!("invalid core_api_url `{raw}`: {err}")))?;
    if uri.scheme().is_none() || uri.authority().is_none() {
        return Err(BridgeError::Config(
            "core_api_url must include scheme and host (e.g. http://127.0.0.1:8080)".into(),
        ));
    }
    Ok(uri)
}
