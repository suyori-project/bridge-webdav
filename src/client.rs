//! Core transport and per-request authentication. Never share bearer headers
//! between requests, including on a reused HTTP connection.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use http::{HeaderMap, HeaderValue, Uri, header::AUTHORIZATION};
use std::sync::Arc;
use suyori_contracts::buffa::MessageField;
use suyori_contracts::connectrpc::Protocol;
use suyori_contracts::connectrpc::client::{ClientConfig, HttpClient};
use suyori_contracts::suyori::api::v1::{
    AuthServiceClient, GetMediaRequest, GetMediaResponse, LibraryServiceClient,
    ListAuthProvidersRequest, ListLibraryEntriesRequest, ListLibraryEntriesResponse,
    ListProfilesRequest, MediaServiceClient, PlaybackServiceClient, ProfileServiceClient,
    ResolvePlaybackRequest, ResolvePlaybackResponse, StopPlaybackSessionRequest,
};
use suyori_contracts::suyori::common::v1::{MediaDomain, PageRequest};
use suyori_plugin_sdk::{SecretString, build_http_client, build_http_client_with_tls, rustls};
use url::{Host, Url};
use uuid::Uuid;

use crate::{
    BridgeError, WebdavBridgeConfig, files::capabilities, handlers::DavError, relay::RelayPolicy,
};

#[derive(Clone)]
pub(crate) struct Api {
    transport: HttpClient,
    config: ClientConfig,
    relay: RelayPolicy,
}

pub(crate) fn origin(raw: &str) -> Result<Uri, BridgeError> {
    let url = Url::parse(raw).map_err(|_| BridgeError::Endpoint)?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
    {
        return Err(BridgeError::Endpoint);
    }
    url.origin()
        .ascii_serialization()
        .parse()
        .map_err(|_| BridgeError::Endpoint)
}

fn trusted_client(ca: &SecretString) -> Result<HttpClient, BridgeError> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    for entry in CertificateDer::pem_slice_iter(ca.expose().as_bytes()) {
        roots
            .add(entry.map_err(|_| BridgeError::Trust)?)
            .map_err(|_| BridgeError::Trust)?;
    }
    if roots.is_empty() {
        return Err(BridgeError::Trust);
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| BridgeError::Trust)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(build_http_client_with_tls(Arc::new(tls)))
}

fn credentials(headers: &HeaderMap) -> Option<(String, HeaderValue)> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let (scheme, payload) = values.next()?.to_str().ok()?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") || values.next().is_some() || payload.len() > 8192 {
        return None;
    }
    let raw = STANDARD.decode(payload).ok()?;
    let (name, secret) = std::str::from_utf8(&raw).ok()?.split_once(':')?;
    if name != "default" && !valid_id(name) {
        return None;
    }
    if secret.is_empty() || !secret.bytes().all(|c| c.is_ascii_graphic() && c != b',') {
        return None;
    }
    let mut bearer = HeaderValue::from_str(&format!("Bearer {secret}")).ok()?;
    bearer.set_sensitive(true);
    Some((name.to_owned(), bearer))
}

pub(crate) fn valid_id(id: &str) -> bool {
    Uuid::try_parse(id).is_ok_and(|value| !value.is_nil() && value.hyphenated().to_string() == id)
}

impl Api {
    pub(crate) fn connect(settings: WebdavBridgeConfig) -> Result<Self, BridgeError> {
        let uri = origin(&settings.core_api_url)?;
        let relay =
            RelayPolicy::from_config(&settings.core_api_url, settings.media_relay_url.as_deref())?;
        if !(1..=300).contains(&settings.request_timeout.as_secs()) {
            return Err(BridgeError::Deadline);
        }
        let transport = match &settings.core_ca {
            Some(ca) if uri.scheme_str() == Some("https") => trusted_client(ca)?,
            Some(_) => return Err(BridgeError::Trust),
            None => build_http_client(&uri).map_err(|_| BridgeError::Trust)?,
        };
        let config = ClientConfig::new(uri)
            .with_protocol(Protocol::Connect)
            .with_default_timeout(settings.request_timeout);
        Ok(Self {
            transport,
            config,
            relay,
        })
    }

    pub(crate) async fn healthy(&self) -> bool {
        AuthServiceClient::new(self.transport.clone(), self.config.clone())
            .list_auth_providers(ListAuthProvidersRequest::default())
            .await
            .is_ok()
    }

    pub(crate) async fn authenticate(&self, headers: &HeaderMap) -> Result<Library, DavError> {
        let (selector, token) = credentials(headers).ok_or(DavError::Login)?;
        let mut defaults = HeaderMap::new();
        defaults.insert(AUTHORIZATION, token);
        let config = self.config.clone().with_default_headers(defaults);
        let profiles = ProfileServiceClient::new(self.transport.clone(), config.clone())
            .list_profiles(ListProfilesRequest::default())
            .await?
            .into_view()
            .to_owned_message();
        let mut matches = profiles.profiles.iter().filter(|p| {
            if selector == "default" {
                p.is_default
            } else {
                p.profile_id == selector
            }
        });
        let selected = matches.next().ok_or(DavError::Forbidden)?;
        if matches.next().is_some() || !valid_id(&selected.profile_id) {
            return Err(DavError::Upstream);
        }
        Ok(Library {
            profile: selected.profile_id.clone(),
            relay: self.relay.clone(),
            entries: LibraryServiceClient::new(self.transport.clone(), config.clone()),
            media: MediaServiceClient::new(self.transport.clone(), config.clone()),
            playback: PlaybackServiceClient::new(self.transport.clone(), config),
        })
    }
}

pub(crate) struct Library {
    pub(crate) profile: String,
    pub(crate) relay: RelayPolicy,
    entries: LibraryServiceClient<HttpClient>,
    media: MediaServiceClient<HttpClient>,
    playback: PlaybackServiceClient<HttpClient>,
}

impl Library {
    pub(crate) async fn page(
        &self,
        domain: MediaDomain,
        token: String,
    ) -> Result<ListLibraryEntriesResponse, DavError> {
        let request = ListLibraryEntriesRequest {
            profile_id: self.profile.clone(),
            domain: Some(domain.into()),
            include_media: true,
            page: MessageField::some(PageRequest {
                page_size: 100,
                page_token: token,
                ..Default::default()
            }),
            ..Default::default()
        };
        Ok(self
            .entries
            .list_library_entries(request)
            .await?
            .into_view()
            .to_owned_message())
    }

    pub(crate) async fn details(
        &self,
        id: &str,
        inventory: bool,
    ) -> Result<GetMediaResponse, DavError> {
        let request = GetMediaRequest {
            profile_id: self.profile.clone(),
            canonical_media_id: id.into(),
            file_client: inventory.then(capabilities).into(),
            ..Default::default()
        };
        Ok(self
            .media
            .get_media(request)
            .await?
            .into_view()
            .to_owned_message())
    }

    pub(crate) async fn open(
        &self,
        id: &str,
        episode: Option<String>,
        option: String,
    ) -> Result<ResolvePlaybackResponse, DavError> {
        let request = ResolvePlaybackRequest {
            profile_id: self.profile.clone(),
            canonical_media_id: id.into(),
            canonical_episode_id: episode,
            preferred_option_id: Some(option),
            client: MessageField::some(capabilities()),
            ..Default::default()
        };
        Ok(self
            .playback
            .resolve_playback(request)
            .await?
            .into_view()
            .to_owned_message())
    }

    pub(crate) async fn stop(&self, id: &str) -> Result<(), DavError> {
        self.playback
            .stop_playback_session(StopPlaybackSessionRequest {
                profile_id: self.profile.clone(),
                playback_session_id: id.into(),
                ..Default::default()
            })
            .await?;
        Ok(())
    }
}
