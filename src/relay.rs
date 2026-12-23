//! Authorized `/media/` relay URL validation (ADR-0011).
//!
//! Ensures the bridge only ever redirects third-party WebDAV clients to
//! Suyori's configured `/media/` relay origin and prefix, never to upstream
//! provider or CDN URLs.

use http::HeaderValue;
use suyori_contracts::suyori::common::v1::DeliveryMode;
use suyori_contracts::suyori::plugin::v1::MediaStreamDescriptor;
use url::{Host, Url};

use crate::BridgeError;
use crate::handlers::DavError;

/// Normalized origin and path prefix for Suyori's authorized `/media/` relay.
#[derive(Clone, Debug)]
pub(crate) struct RelayPolicy {
    origin: String,
    prefix: String,
}

impl RelayPolicy {
    /// Build a policy from `core_api_url` and an optional `media_relay_url` override.
    pub(crate) fn from_config(
        core_api_url: &str,
        media_relay_url: Option<&str>,
    ) -> Result<Self, BridgeError> {
        match media_relay_url {
            Some(raw) => Self::parse_base(raw),
            None => {
                let origin = crate::client::origin(core_api_url)?
                    .to_string()
                    .trim_end_matches('/')
                    .to_owned();
                Ok(Self {
                    origin,
                    prefix: "/media/".to_owned(),
                })
            }
        }
    }

    fn parse_base(raw: &str) -> Result<Self, BridgeError> {
        if has_forbidden_chars(raw) || has_raw_dot_segments(raw) {
            return Err(BridgeError::RelayUrl);
        }
        let url = Url::parse(raw).map_err(|_| BridgeError::RelayUrl)?;
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
            || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        {
            return Err(BridgeError::RelayUrl);
        }
        let path = url.path();
        let prefix = if path == "/" || path.is_empty() {
            "/media/".to_owned()
        } else {
            if !has_safe_segments(path) {
                return Err(BridgeError::RelayUrl);
            }
            if path.ends_with('/') {
                path.to_owned()
            } else {
                format!("{path}/")
            }
        };
        Ok(Self {
            origin: url.origin().ascii_serialization(),
            prefix,
        })
    }

    /// Validate that a stream uses `DELIVERY_MODE_DIRECT_STREAM`, carries no
    /// custom upstream headers, and points to this authorized `/media/` relay.
    pub(crate) fn authorize_stream(
        &self,
        stream: &MediaStreamDescriptor,
    ) -> Result<HeaderValue, DavError> {
        if !stream.required_headers.is_empty()
            || stream.delivery_mode.as_known() != Some(DeliveryMode::DELIVERY_MODE_DIRECT_STREAM)
        {
            return Err(DavError::Upstream);
        }
        let authorized = self.authorize_url(&stream.stream_url)?;
        let mut header = HeaderValue::from_str(&authorized).map_err(|_| DavError::Upstream)?;
        header.set_sensitive(true);
        Ok(header)
    }

    fn authorize_url(&self, raw: &str) -> Result<String, DavError> {
        if raw.is_empty()
            || raw.len() > 8192
            || has_forbidden_chars(raw)
            || has_raw_dot_segments(raw)
        {
            return Err(DavError::Upstream);
        }
        let url = if raw.starts_with('/') {
            if raw.starts_with("//") {
                return Err(DavError::Upstream);
            }
            Url::parse(&format!("{}{raw}", self.origin)).map_err(|_| DavError::Upstream)?
        } else {
            Url::parse(raw).map_err(|_| DavError::Upstream)?
        };
        if !matches!(url.scheme(), "https" | "http")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
            || url.origin().ascii_serialization() != self.origin
        {
            return Err(DavError::Upstream);
        }
        let Some(rest) = url.path().strip_prefix(&self.prefix) else {
            return Err(DavError::Upstream);
        };
        if rest.is_empty() || !has_safe_segments(url.path()) {
            return Err(DavError::Upstream);
        }
        Ok(url.into())
    }
}

fn has_forbidden_chars(raw: &str) -> bool {
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return true;
    }
    let bytes = raw.as_bytes();
    for window in bytes.windows(3) {
        if window[0] == b'%' {
            let pair = [
                window[1].to_ascii_lowercase(),
                window[2].to_ascii_lowercase(),
            ];
            if matches!(&pair, b"2e" | b"2f" | b"5c") {
                return true;
            }
        }
    }
    false
}

fn has_raw_dot_segments(raw: &str) -> bool {
    let without_query = raw.split(['?', '#']).next().unwrap_or(raw);
    let path = if let Some((_, after_scheme)) = without_query.split_once("://") {
        after_scheme
            .split_once('/')
            .map(|(_, rest)| rest)
            .unwrap_or("")
    } else {
        without_query
    };
    path.split('/').any(|seg| seg == "." || seg == "..")
}

fn has_safe_segments(path: &str) -> bool {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    !trimmed.is_empty()
        && trimmed
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}
