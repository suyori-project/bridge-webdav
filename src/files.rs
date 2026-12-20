//! Resource paths and file metadata derived from Core's owner-scoped views.

use axum::response::{IntoResponse, Response};
use http::{
    HeaderValue, StatusCode,
    header::{LOCATION, REFERRER_POLICY},
};
use percent_encoding::percent_decode_str;
use std::collections::HashSet;
use std::time::{Duration, UNIX_EPOCH};
use suyori_contracts::buffa::EnumValue;
use suyori_contracts::suyori::api::v1::{CanonicalMedia, GetMediaResponse, MediaFile};
use suyori_contracts::suyori::common::v1::{ClientCapabilities, HdrProfile, MediaDomain};
use url::Url;

use crate::client::{Library, valid_id};
use crate::handlers::DavError;
use crate::xml::Resource;

pub(crate) const DOMAINS: [(&str, MediaDomain); 3] = [
    ("Anime", MediaDomain::MEDIA_DOMAIN_ANIME),
    ("Shows", MediaDomain::MEDIA_DOMAIN_SHOW),
    ("Movies", MediaDomain::MEDIA_DOMAIN_MOVIE),
];

pub(crate) fn domain(name: &str) -> Result<MediaDomain, DavError> {
    DOMAINS
        .into_iter()
        .find(|(n, _)| n == &name)
        .map(|(_, d)| d)
        .ok_or(DavError::Missing)
}

pub(crate) fn segments(path: &str) -> Result<Vec<String>, DavError> {
    if path == "/" {
        return Ok(Vec::new());
    }
    let raw = path.strip_prefix('/').ok_or(DavError::Invalid)?;
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    if raw.split('/').count() > 3 {
        return Err(DavError::Missing);
    }
    raw.split('/')
        .map(|piece| {
            let s = percent_decode_str(piece)
                .decode_utf8()
                .map_err(|_| DavError::Invalid)?;
            if s.is_empty()
                || matches!(s.as_ref(), "." | "..")
                || s.contains(['/', '\\'])
                || s.chars().any(char::is_control)
            {
                return Err(DavError::Invalid);
            }
            Ok(s.into_owned())
        })
        .collect()
}

fn media_dir(media: &CanonicalMedia, expected: MediaDomain) -> Result<String, DavError> {
    let id = &media.r#ref.canonical_id;
    if !valid_id(id)
        || media.r#ref.domain.as_known() != Some(expected)
        || media.metadata.domain.as_known() != Some(expected)
    {
        return Err(DavError::Upstream);
    }
    let title = pick_title(media).unwrap_or_else(|| id.clone());
    Ok(format!("{} [{id}]", sanitize_filename_component(&title)))
}

pub(crate) async fn directories(
    api: &Library,
    name: &str,
    scope: MediaDomain,
) -> Result<Vec<Resource>, DavError> {
    let mut result = Vec::new();
    let mut tokens = HashSet::new();
    let mut ids = HashSet::new();
    let mut token = String::new();
    loop {
        let page = api.page(scope, token).await?;
        if page.entries.len() != page.media.len() || page.entries.len() > 100 {
            return Err(DavError::Upstream);
        }
        if result.len() + page.entries.len() > 50_000 {
            return Err(DavError::TooLarge);
        }
        for (entry, item) in page.entries.iter().zip(&page.media) {
            if entry.profile_id != api.profile
                || entry.media.canonical_id != item.r#ref.canonical_id
                || entry.media.domain.as_known() != Some(scope)
                || !ids.insert(item.r#ref.canonical_id.clone())
            {
                return Err(DavError::Upstream);
            }
            let dir = media_dir(item, scope)?;
            result.push(Resource::directory(&[name, &dir]));
        }
        token = page.page.next_page_token.clone();
        if token.is_empty() {
            break;
        }
        if page.entries.is_empty() || token.len() > 1024 || !tokens.insert(token.clone()) {
            return Err(DavError::Upstream);
        }
    }
    Ok(result)
}

pub(crate) async fn detail(
    api: &Library,
    name: &str,
    dir: &str,
    inventory: bool,
) -> Result<GetMediaResponse, DavError> {
    let scope = domain(name)?;
    let (_, id) = dir
        .strip_suffix(']')
        .and_then(|s| s.rsplit_once(" ["))
        .ok_or(DavError::Missing)?;
    if !valid_id(id) {
        return Err(DavError::Missing);
    }
    let reply = api.details(id, inventory).await?;
    let item = &reply.media;
    if item.r#ref.canonical_id != id
        || item.r#ref.domain.as_known() != Some(scope)
        || item.profile_entry.profile_id != api.profile
        || item.profile_entry.media.canonical_id != id
        || media_dir(item, scope)? != dir
    {
        return Err(DavError::Missing);
    }
    Ok(reply)
}

fn file_type(name: &str) -> Option<(&'static str, &'static str)> {
    match name.to_ascii_lowercase().as_str() {
        "mkv" | "matroska" => Some(("mkv", "video/x-matroska")),
        "mp4" => Some(("mp4", "video/mp4")),
        "webm" => Some(("webm", "video/webm")),
        "m4v" => Some(("m4v", "video/mp4")),
        "mov" => Some(("mov", "video/quicktime")),
        "ts" | "mpegts" => Some(("ts", "video/mp2t")),
        _ => None,
    }
}

pub(crate) struct File<'a> {
    pub(crate) title: String,
    pub(crate) mime: &'static str,
    pub(crate) info: &'a MediaFile,
}

impl File<'_> {
    pub(crate) fn modified(&self) -> Option<String> {
        let seconds = self.info.modified_at.as_option()?.seconds;
        if !(0..=253_402_300_799).contains(&seconds) {
            return None;
        }
        UNIX_EPOCH
            .checked_add(Duration::from_secs(seconds as u64))
            .map(httpdate::fmt_http_date)
    }
}

/// Expose the highest-ranked supported file per episode. WebDAV has no
/// playback option picker. Preserve the precise option for resolution.
pub(crate) fn files(reply: &GetMediaResponse) -> Result<Vec<File<'_>>, DavError> {
    let id = &reply.media.r#ref.canonical_id;
    let inventory = reply.file_inventory.as_option().ok_or(DavError::Upstream)?;
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for info in &inventory.files {
        let Some((ext, mime)) = file_type(&info.container) else {
            continue;
        };
        if info.option_id.is_empty() || info.size_bytes == 0 {
            return Err(DavError::Upstream);
        }
        if !seen.insert(&info.canonical_episode_id) {
            continue;
        }
        let title = if let Some(episode) = info.canonical_episode_id.as_deref() {
            let meta = reply
                .episodes
                .iter()
                .find(|e| {
                    e.episode_ref.canonical_episode_id == episode
                        && e.episode_ref.canonical_media_id == *id
                        && valid_id(episode)
                })
                .ok_or(DavError::Upstream)?;
            let ep = &meta.episode_ref;
            let lead = match ep.season_number {
                Some(season) => format!("S{season:02}E{:02}", ep.episode_number),
                None => format!("Episode {:02}", ep.episode_number),
            };
            let label = meta
                .titles
                .iter()
                .find(|t| !t.value.trim().is_empty())
                .map(|t| format!(" - {}", sanitize_filename_component(&t.value)))
                .unwrap_or_default();
            format!("{lead}{label} [{episode}].{ext}")
        } else {
            let label = pick_title(&reply.media).unwrap_or_else(|| id.clone());
            format!("{} [{id}].{ext}", sanitize_filename_component(&label))
        };
        result.push(File { title, mime, info });
    }
    Ok(result)
}

pub(crate) async fn redirect(
    api: &Library,
    media: &str,
    file: &File<'_>,
) -> Result<Response, DavError> {
    let result = api
        .open(
            media,
            file.info.canonical_episode_id.clone(),
            file.info.option_id.clone(),
        )
        .await?;
    let stream = result
        .primary_stream
        .as_option()
        .ok_or(DavError::Upstream)?;
    let url = &stream.stream_url;
    // 307 cannot instruct clients to create request headers. Explicitly
    // negotiate a header-free URL and reject stale or incompatible results.
    let ok = result.selected_option_id == file.info.option_id
        && stream.required_headers.is_empty()
        && file_type(&stream.container) == file_type(&file.info.container)
        && stream.size_bytes == file.info.size_bytes
        && !stream.session_id.is_empty()
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && !url.contains('\\')
        && Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        });
    let Some(mut location) = HeaderValue::from_str(url).ok().filter(|_| ok) else {
        if !stream.session_id.is_empty() {
            api.stop(&stream.session_id).await?;
        }
        return Err(DavError::Upstream);
    };
    location.set_sensitive(true);
    let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
    response.headers_mut().insert(LOCATION, location);
    response
        .headers_mut()
        .insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    Ok(response)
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
        .filter(|&c| !c.is_control() && c != '\u{fffe}' && c != '\u{ffff}')
        .take(160)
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

pub(crate) fn capabilities() -> ClientCapabilities {
    ClientCapabilities {
        client_id: "bridge-webdav".to_owned(),
        platform: "webdav-bridge".to_owned(),
        player_engine: "external".to_owned(),
        direct_containers: vec![
            "mkv".into(),
            "mp4".into(),
            "webm".into(),
            "m4v".into(),
            "mov".into(),
            "ts".into(),
        ],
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
        supports_custom_headers: false,
        max_bit_depth: 10,
        ..Default::default()
    }
}
