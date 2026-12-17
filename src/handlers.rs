//! Axum WebDAV HTTP router and RFC 4918 handlers (`OPTIONS`, `PROPFIND`, `HEAD`, `GET`).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{ALLOW, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use axum::http::{HeaderName, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::connectrpc::client::ClientTransport;
use suyori_contracts::connectrpc::{ConnectError, ErrorCode};
use suyori_contracts::suyori::api::v1::{
    CanonicalMedia, GetMediaRequest, ResolvePlaybackRequest, SearchMediaRequest,
};
use suyori_contracts::suyori::common::v1::{
    ClientCapabilities, HdrProfile, MediaDomain, PageRequest,
};
use suyori_contracts::suyori::plugin::v1::EpisodeMetadata;
use url::Url;

use crate::WebdavBridgeConfig;
use crate::client::SuyoriPublicClient;
use crate::xml::{DavResource, encode_href, render_finite_depth_error, render_multistatus};

const ALLOWED_METHODS: &str = "OPTIONS, PROPFIND, HEAD, GET";
const DEFAULT_MEDIA_CONTENT_TYPE: &str = "video/x-matroska";
const DEFAULT_PAGE_SIZE: u32 = 200;

static HEADER_DAV: HeaderName = HeaderName::from_static("dav");
static HEADER_MS_AUTHOR_VIA: HeaderName = HeaderName::from_static("ms-author-via");

#[derive(Clone)]
struct WebdavState<T> {
    client: SuyoriPublicClient<T>,
    config: Arc<WebdavBridgeConfig>,
}

/// Assemble an [`axum::Router`] serving the stateless read-only WebDAV protocol bridge.
pub fn build_app<T>(client: SuyoriPublicClient<T>, config: WebdavBridgeConfig) -> Router
where
    T: ClientTransport + Clone + Send + Sync + 'static,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let state = WebdavState {
        client,
        config: Arc::new(config),
    };

    Router::new().fallback(handle_webdav::<T>).with_state(state)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
    Infinity,
}

async fn handle_webdav<T>(
    State(state): State<WebdavState<T>>,
    req: Request<Body>,
) -> Result<Response, DavHttpError>
where
    T: ClientTransport + Clone + Send + Sync + 'static,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let method = req.method().as_str().to_owned();
    let raw_path = req.uri().path().to_owned();

    if raw_path == "/healthz" && (method == "GET" || method == "HEAD") {
        return Ok(StatusCode::OK.into_response());
    }

    if method == "OPTIONS" {
        return Ok(options_response());
    }

    let client = client_for_request(&state.client, req.headers())?;
    let segments = decode_path_segments(&raw_path)?;

    match method.as_str() {
        "PROPFIND" => {
            let depth = parse_depth(req.headers())?;
            if depth == Depth::Infinity {
                return Ok(forbidden_finite_depth_response());
            }
            handle_propfind(&client, &state.config.profile_id, &segments, depth).await
        }
        "GET" | "HEAD" => {
            let is_head = method == "HEAD";
            handle_get_or_head(&client, &state.config.profile_id, &segments, is_head).await
        }
        _ => {
            let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
            resp.headers_mut()
                .insert(ALLOW, HeaderValue::from_static(ALLOWED_METHODS));
            Ok(resp)
        }
    }
}

fn options_response() -> Response {
    let mut resp = StatusCode::OK.into_response();
    let headers = resp.headers_mut();
    headers.insert(HEADER_DAV.clone(), HeaderValue::from_static("1"));
    headers.insert(ALLOW, HeaderValue::from_static(ALLOWED_METHODS));
    headers.insert(
        HEADER_MS_AUTHOR_VIA.clone(),
        HeaderValue::from_static("DAV"),
    );
    resp
}

fn forbidden_finite_depth_response() -> Response {
    let mut resp = (StatusCode::FORBIDDEN, render_finite_depth_error()).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    resp
}

fn multistatus_response(resources: &[DavResource]) -> Response {
    let body = render_multistatus(resources);
    let mut resp = (StatusCode::MULTI_STATUS, body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    resp
}

async fn handle_propfind<T>(
    client: &SuyoriPublicClient<T>,
    profile_id: &str,
    segments: &[String],
    depth: Depth,
) -> Result<Response, DavHttpError>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    match segments {
        [] => {
            let mut resources = vec![DavResource {
                href: "/".to_owned(),
                display_name: "Suyori".to_owned(),
                is_collection: true,
                content_type: None,
                content_length: None,
                etag: None,
            }];
            if depth == Depth::One {
                for (name, _) in domain_roots() {
                    resources.push(DavResource {
                        href: encode_href(&[name], true),
                        display_name: name.to_owned(),
                        is_collection: true,
                        content_type: None,
                        content_length: None,
                        etag: None,
                    });
                }
            }
            Ok(multistatus_response(&resources))
        }
        [domain_seg] => {
            let (domain_name, domain) = parse_domain_segment(domain_seg)?;
            let mut resources = vec![DavResource {
                href: encode_href(&[domain_name], true),
                display_name: domain_name.to_owned(),
                is_collection: true,
                content_type: None,
                content_length: None,
                etag: None,
            }];
            if depth == Depth::One {
                let resp = client
                    .search_media(SearchMediaRequest {
                        profile_id: profile_id.to_owned(),
                        domain: Some(EnumValue::from(domain)),
                        query: String::new(),
                        page: MessageField::some(PageRequest {
                            page_size: DEFAULT_PAGE_SIZE,
                            page_token: String::new(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                    .await
                    .map_err(DavHttpError::from_connect)?;

                for item in &resp.items {
                    if let Some((seg_name, cid)) = format_media_dir_segment(item) {
                        resources.push(DavResource {
                            href: encode_href(&[domain_name, &seg_name], true),
                            display_name: seg_name,
                            is_collection: true,
                            content_type: None,
                            content_length: None,
                            etag: Some(format!("\"{cid}\"")),
                        });
                    }
                }
            }
            Ok(multistatus_response(&resources))
        }
        [domain_seg, title_seg] => {
            let (domain_name, domain) = parse_domain_segment(domain_seg)?;
            let media_id = resolve_media_id(client, profile_id, domain, title_seg).await?;
            let get_resp = client
                .get_media(GetMediaRequest {
                    profile_id: profile_id.to_owned(),
                    canonical_media_id: media_id.clone(),
                    ..Default::default()
                })
                .await
                .map_err(DavHttpError::from_connect)?;

            let media = get_resp
                .media
                .as_option()
                .ok_or_else(|| DavHttpError::new(StatusCode::NOT_FOUND, "media not found"))?;
            let (canonical_dir, cid) = format_media_dir_segment(media)
                .unwrap_or_else(|| (title_seg.clone(), media_id.clone()));

            let mut resources = vec![DavResource {
                href: encode_href(&[domain_name, &canonical_dir], true),
                display_name: canonical_dir.clone(),
                is_collection: true,
                content_type: None,
                content_length: None,
                etag: Some(format!("\"{cid}\"")),
            }];

            if depth == Depth::One {
                let files = build_media_file_entries(media, &get_resp.episodes);
                for file in files {
                    resources.push(DavResource {
                        href: encode_href(&[domain_name, &canonical_dir, &file.filename], false),
                        display_name: file.filename,
                        is_collection: false,
                        content_type: Some(DEFAULT_MEDIA_CONTENT_TYPE.to_owned()),
                        content_length: None,
                        etag: Some(format!("\"{}\"", file.etag_key)),
                    });
                }
            }

            Ok(multistatus_response(&resources))
        }
        [domain_seg, title_seg, file_seg] => {
            let (domain_name, domain) = parse_domain_segment(domain_seg)?;
            let media_id = resolve_media_id(client, profile_id, domain, title_seg).await?;
            let get_resp = client
                .get_media(GetMediaRequest {
                    profile_id: profile_id.to_owned(),
                    canonical_media_id: media_id.clone(),
                    ..Default::default()
                })
                .await
                .map_err(DavHttpError::from_connect)?;

            let media = get_resp
                .media
                .as_option()
                .ok_or_else(|| DavHttpError::new(StatusCode::NOT_FOUND, "media not found"))?;
            let (canonical_dir, _) = format_media_dir_segment(media)
                .unwrap_or_else(|| (title_seg.clone(), media_id.clone()));
            let files = build_media_file_entries(media, &get_resp.episodes);
            let matched = match_file_entry(&files, &media_id, file_seg)
                .ok_or_else(|| DavHttpError::new(StatusCode::NOT_FOUND, "media file not found"))?;

            let resource = DavResource {
                href: encode_href(&[domain_name, &canonical_dir, &matched.filename], false),
                display_name: matched.filename.clone(),
                is_collection: false,
                content_type: Some(DEFAULT_MEDIA_CONTENT_TYPE.to_owned()),
                content_length: None,
                etag: Some(format!("\"{}\"", matched.etag_key)),
            };
            Ok(multistatus_response(&[resource]))
        }
        _ => Err(DavHttpError::new(
            StatusCode::NOT_FOUND,
            "resource not found",
        )),
    }
}

async fn handle_get_or_head<T>(
    client: &SuyoriPublicClient<T>,
    profile_id: &str,
    segments: &[String],
    is_head: bool,
) -> Result<Response, DavHttpError>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    match segments {
        [] => Ok(collection_info_response("Suyori WebDAV root\n", is_head)),
        [domain_seg] => {
            let (domain_name, _) = parse_domain_segment(domain_seg)?;
            Ok(collection_info_response(
                &format!("{domain_name}/\n"),
                is_head,
            ))
        }
        [domain_seg, title_seg] => {
            let (_, domain) = parse_domain_segment(domain_seg)?;
            let media_id = resolve_media_id(client, profile_id, domain, title_seg).await?;
            let _ = client
                .get_media(GetMediaRequest {
                    profile_id: profile_id.to_owned(),
                    canonical_media_id: media_id,
                    ..Default::default()
                })
                .await
                .map_err(DavHttpError::from_connect)?;
            Ok(collection_info_response(
                &format!("{title_seg}/\n"),
                is_head,
            ))
        }
        [domain_seg, title_seg, file_seg] => {
            let (_, domain) = parse_domain_segment(domain_seg)?;
            let media_id = resolve_media_id(client, profile_id, domain, title_seg).await?;
            let episode_id = resolve_episode_id(client, profile_id, &media_id, file_seg).await?;

            let resolved = client
                .resolve_playback(ResolvePlaybackRequest {
                    profile_id: profile_id.to_owned(),
                    canonical_media_id: media_id,
                    canonical_episode_id: episode_id,
                    client: MessageField::some(webdav_client_capabilities()),
                    preferred_option_id: None,
                    ..Default::default()
                })
                .await
                .map_err(DavHttpError::from_connect)?;

            let stream = resolved.primary_stream.as_option().ok_or_else(|| {
                DavHttpError::new(
                    StatusCode::BAD_GATEWAY,
                    "core returned playback resolution without primary stream descriptor",
                )
            })?;

            let redirect_url = validate_redirect_url(&stream.stream_url)?;
            let location = HeaderValue::from_str(&redirect_url).map_err(|_| {
                DavHttpError::new(
                    StatusCode::BAD_GATEWAY,
                    "resolved stream URL contains invalid HTTP header bytes",
                )
            })?;

            let mut resp = StatusCode::TEMPORARY_REDIRECT.into_response();
            resp.headers_mut().insert(LOCATION, location);
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Ok(resp)
        }
        _ => Err(DavHttpError::new(
            StatusCode::NOT_FOUND,
            "resource not found",
        )),
    }
}

fn collection_info_response(body: &str, is_head: bool) -> Response {
    let mut resp = if is_head {
        StatusCode::OK.into_response()
    } else {
        (StatusCode::OK, body.to_owned()).into_response()
    };
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

#[derive(Debug, Clone)]
struct VirtualFileEntry {
    filename: String,
    episode_id: Option<String>,
    etag_key: String,
}

fn build_media_file_entries(
    media: &CanonicalMedia,
    episodes: &[EpisodeMetadata],
) -> Vec<VirtualFileEntry> {
    let media_id = media
        .r#ref
        .as_option()
        .map(|r| r.canonical_id.clone())
        .unwrap_or_default();

    if episodes.is_empty() {
        let title = pick_title(media).unwrap_or_else(|| media_id.clone());
        let clean = sanitize_filename_component(&title);
        return vec![VirtualFileEntry {
            filename: format!("{clean} [{media_id}].mkv"),
            episode_id: None,
            etag_key: media_id,
        }];
    }

    episodes
        .iter()
        .filter_map(|ep| {
            let ep_ref = ep.episode_ref.as_option()?;
            let ep_id = ep_ref.canonical_episode_id.clone();
            if ep_id.is_empty() {
                return None;
            }
            let ep_title = ep
                .titles
                .iter()
                .find(|t| t.language.eq_ignore_ascii_case("en") && !t.value.trim().is_empty())
                .or_else(|| ep.titles.iter().find(|t| !t.value.trim().is_empty()))
                .map(|t| sanitize_filename_component(&t.value))
                .unwrap_or_else(|| format!("Episode {:02}", ep_ref.episode_number));

            let prefix = match ep_ref.season_number {
                Some(season) => format!("S{season:02}E{:02}", ep_ref.episode_number),
                None => format!("Episode {:02}", ep_ref.episode_number),
            };
            let filename = format!("{prefix} - {ep_title} [{ep_id}].mkv");
            Some(VirtualFileEntry {
                filename,
                episode_id: Some(ep_id.clone()),
                etag_key: ep_id,
            })
        })
        .collect()
}

fn match_file_entry<'a>(
    entries: &'a [VirtualFileEntry],
    media_id: &str,
    requested_segment: &str,
) -> Option<&'a VirtualFileEntry> {
    if let Some(exact) = entries.iter().find(|e| e.filename == requested_segment) {
        return Some(exact);
    }
    let stem = strip_media_extension(requested_segment);
    if let Some(id) = extract_bracketed_id(stem) {
        if id == media_id {
            return entries.iter().find(|e| e.episode_id.is_none());
        }
        return entries.iter().find(|e| e.episode_id.as_deref() == Some(id));
    }
    None
}

async fn resolve_media_id<T>(
    client: &SuyoriPublicClient<T>,
    profile_id: &str,
    domain: MediaDomain,
    title_segment: &str,
) -> Result<String, DavHttpError>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if let Some(id) = extract_bracketed_id(title_segment) {
        return Ok(id.to_owned());
    }

    let resp = client
        .search_media(SearchMediaRequest {
            profile_id: profile_id.to_owned(),
            domain: Some(EnumValue::from(domain)),
            query: title_segment.to_owned(),
            page: MessageField::some(PageRequest {
                page_size: 25,
                page_token: String::new(),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .map_err(DavHttpError::from_connect)?;

    for item in &resp.items {
        let Some(cid) = item
            .r#ref
            .as_option()
            .map(|r| r.canonical_id.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if cid == title_segment {
            return Ok(cid.to_owned());
        }
        if let Some(title) = pick_title(item)
            && sanitize_filename_component(&title).eq_ignore_ascii_case(title_segment)
        {
            return Ok(cid.to_owned());
        }
    }

    Err(DavHttpError::new(
        StatusCode::NOT_FOUND,
        "media directory not found",
    ))
}

async fn resolve_episode_id<T>(
    client: &SuyoriPublicClient<T>,
    profile_id: &str,
    media_id: &str,
    file_segment: &str,
) -> Result<Option<String>, DavHttpError>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let stem = strip_media_extension(file_segment);
    if let Some(bracket_id) = extract_bracketed_id(stem) {
        if bracket_id == media_id {
            return Ok(None);
        }
        return Ok(Some(bracket_id.to_owned()));
    }

    let resp = client
        .get_media(GetMediaRequest {
            profile_id: profile_id.to_owned(),
            canonical_media_id: media_id.to_owned(),
            ..Default::default()
        })
        .await
        .map_err(DavHttpError::from_connect)?;
    let media = resp
        .media
        .as_option()
        .ok_or_else(|| DavHttpError::new(StatusCode::NOT_FOUND, "media not found"))?;
    let files = build_media_file_entries(media, &resp.episodes);
    let matched = match_file_entry(&files, media_id, file_segment)
        .ok_or_else(|| DavHttpError::new(StatusCode::NOT_FOUND, "media file not found"))?;
    Ok(matched.episode_id.clone())
}

/// Format a [`CanonicalMedia`] directory segment as `<Sanitized Title> [<canonical_id>]`.
pub fn format_media_dir_segment(media: &CanonicalMedia) -> Option<(String, String)> {
    let cid = media.r#ref.as_option()?.canonical_id.trim();
    if cid.is_empty() {
        return None;
    }
    let title = pick_title(media).unwrap_or_else(|| cid.to_owned());
    let clean = sanitize_filename_component(&title);
    Some((format!("{clean} [{cid}]"), cid.to_owned()))
}

fn pick_title(media: &CanonicalMedia) -> Option<String> {
    let meta = media.metadata.as_option()?;
    if let Some(en) = meta
        .titles
        .iter()
        .find(|t| t.language.eq_ignore_ascii_case("en") && !t.value.trim().is_empty())
    {
        return Some(en.value.clone());
    }
    meta.titles
        .iter()
        .find(|t| !t.value.trim().is_empty())
        .map(|t| t.value.clone())
}

fn sanitize_filename_component(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .filter(|&c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            other => other,
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim().trim_matches('.');
    if trimmed.is_empty() {
        "Untitled".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn strip_media_extension(name: &str) -> &str {
    for ext in [".mkv", ".mp4", ".webm", ".m4v", ".ts", ".avi"] {
        if let Some(stripped) = name.strip_suffix(ext) {
            return stripped;
        }
    }
    name
}

fn extract_bracketed_id(segment: &str) -> Option<&str> {
    let trimmed = segment.trim();
    let without_close = trimmed.strip_suffix(']')?;
    let open_idx = without_close.rfind('[')?;
    let id = without_close[open_idx + 1..].trim();
    if id.is_empty() { None } else { Some(id) }
}

fn domain_roots() -> [(&'static str, MediaDomain); 3] {
    [
        ("Anime", MediaDomain::MEDIA_DOMAIN_ANIME),
        ("Shows", MediaDomain::MEDIA_DOMAIN_SHOW),
        ("Movies", MediaDomain::MEDIA_DOMAIN_MOVIE),
    ]
}

fn parse_domain_segment(segment: &str) -> Result<(&'static str, MediaDomain), DavHttpError> {
    for (canonical_name, domain) in domain_roots() {
        if segment.eq_ignore_ascii_case(canonical_name) {
            return Ok((canonical_name, domain));
        }
    }
    Err(DavHttpError::new(
        StatusCode::NOT_FOUND,
        "unknown media domain collection",
    ))
}

fn decode_path_segments(raw_path: &str) -> Result<Vec<String>, DavHttpError> {
    let mut out = Vec::new();
    for raw_seg in raw_path.split('/') {
        if raw_seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_str(raw_seg)
            .decode_utf8()
            .map_err(|_| DavHttpError::new(StatusCode::BAD_REQUEST, "invalid UTF-8 path segment"))?
            .into_owned();
        if decoded == "." || decoded == ".." || decoded.contains('/') || decoded.contains('\0') {
            return Err(DavHttpError::new(
                StatusCode::BAD_REQUEST,
                "invalid path traversal segment",
            ));
        }
        out.push(decoded);
    }
    Ok(out)
}

fn parse_depth(headers: &axum::http::HeaderMap) -> Result<Depth, DavHttpError> {
    let Some(raw) = headers.get("depth") else {
        return Ok(Depth::One);
    };
    let val = raw
        .to_str()
        .map_err(|_| DavHttpError::new(StatusCode::BAD_REQUEST, "invalid Depth header"))?;
    match val.trim().to_ascii_lowercase().as_str() {
        "0" => Ok(Depth::Zero),
        "1" => Ok(Depth::One),
        "infinity" => Ok(Depth::Infinity),
        _ => Err(DavHttpError::new(
            StatusCode::BAD_REQUEST,
            "Depth header must be 0, 1, or infinity",
        )),
    }
}

fn client_for_request<T>(
    base: &SuyoriPublicClient<T>,
    headers: &axum::http::HeaderMap,
) -> Result<SuyoriPublicClient<T>, DavHttpError>
where
    T: ClientTransport + Clone,
    <T::ResponseBody as suyori_contracts::connectrpc::http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if let Some(auth) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(token) = auth
            .trim()
            .strip_prefix("Bearer ")
            .or_else(|| auth.trim().strip_prefix("bearer "))
        && !token.trim().is_empty()
    {
        return base.with_bearer_token(token.trim()).map_err(|_| {
            DavHttpError::new(StatusCode::BAD_REQUEST, "invalid Authorization header")
        });
    }
    Ok(base.clone())
}

fn webdav_client_capabilities() -> ClientCapabilities {
    ClientCapabilities {
        client_id: "bridge-webdav".to_owned(),
        platform: "webdav-bridge".to_owned(),
        player_engine: "external".to_owned(),
        direct_containers: vec!["mkv".into(), "mp4".into(), "webm".into()],
        video_codecs: vec!["h264".into(), "hevc".into(), "av1".into()],
        audio_codecs: vec![
            "aac".into(),
            "flac".into(),
            "opus".into(),
            "eac3".into(),
            "ac3".into(),
            "truehd".into(),
            "dts-hd".into(),
        ],
        subtitle_formats: vec!["ass".into(), "srt".into(), "webvtt".into(), "pgs".into()],
        hdr_profiles: vec![
            EnumValue::from(HdrProfile::HDR_PROFILE_SDR),
            EnumValue::from(HdrProfile::HDR_PROFILE_HDR10),
            EnumValue::from(HdrProfile::HDR_PROFILE_HDR10_PLUS),
            EnumValue::from(HdrProfile::HDR_PROFILE_DOLBY_VISION),
            EnumValue::from(HdrProfile::HDR_PROFILE_HLG),
        ],
        max_height: 2160,
        max_audio_channels: 8,
        supports_embedded_fonts: true,
        supports_chapters: true,
        supports_direct_redirect: true,
        ..Default::default()
    }
}

fn validate_redirect_url(raw: &str) -> Result<String, DavHttpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(['\r', '\n', '\0']) {
        return Err(DavHttpError::new(
            StatusCode::BAD_GATEWAY,
            "core returned an invalid redirect stream URL",
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| {
        DavHttpError::new(
            StatusCode::BAD_GATEWAY,
            "core returned a malformed redirect stream URL",
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(DavHttpError::new(
            StatusCode::BAD_GATEWAY,
            "resolved stream URL must be an http:// or https:// URL",
        ));
    }
    Ok(parsed.to_string())
}

#[derive(Debug)]
struct DavHttpError {
    status: StatusCode,
    message: String,
}

impl DavHttpError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn from_connect(err: ConnectError) -> Self {
        let status = match err.code {
            ErrorCode::InvalidArgument => StatusCode::BAD_REQUEST,
            ErrorCode::Unauthenticated => StatusCode::UNAUTHORIZED,
            ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::DeadlineExceeded => StatusCode::GATEWAY_TIMEOUT,
            ErrorCode::Unavailable => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self {
            status,
            message: err
                .message
                .unwrap_or_else(|| format!("upstream core RPC error ({:?})", err.code)),
        }
    }
}

impl IntoResponse for DavHttpError {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}
