//! Test-only ConnectRPC peer. Production uses only an HTTP(S) transport.
use axum::{
    extract::{Path, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE},
    },
    response::{IntoResponse, Response as HttpResponse},
    routing::get,
};
use std::collections::HashSet;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use suyori_bridge_webdav::{WebdavBridgeConfig, build_router};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router, Server, ServiceRequest,
    ServiceResult,
};
use suyori_contracts::suyori::{
    api::v1::*,
    common::v1::*,
    plugin::v1::{EpisodeMetadata, MediaMetadata, MediaStreamDescriptor},
};
use tokio::net::TcpListener;

pub const PROFILE: &str = "01950000-0000-7000-8000-000000000001";
pub const MOVIE: &str = "01950000-0000-7000-8000-000000000002";
pub const OTHER: &str = "01950000-0000-7000-8000-000000000003";
pub const SHOW: &str = "01950000-0000-7000-8000-000000000004";
pub const EP: &str = "01950000-0000-7000-8000-000000000005";
pub const UPSTREAM_CDN: &str = "https://cdn.example.test/video.mp4";
pub const RELAY_PAYLOAD: &[u8] = b"0123456789abcdefSUYORI_WEBDAV_RELAY_PAYLOAD";

#[derive(Default)]
pub struct Peer {
    pub opens: AtomicUsize,
    pub stops: AtomicUsize,
    pub mode: AtomicUsize,
    pub relay_origin: Mutex<String>,
    pub revoked: Mutex<HashSet<String>>,
}

impl Peer {
    pub fn relay_stream_url(&self) -> String {
        format!(
            "{}/media/streams/ticket-play",
            self.relay_origin.lock().unwrap()
        )
    }
}

pub async fn start() -> (String, Arc<Peer>) {
    let peer = Arc::new(Peer::default());
    let router = AuthServiceExt::register(peer.clone(), Router::new());
    let router = ProfileServiceExt::register(peer.clone(), router);
    let router = LibraryServiceExt::register(peer.clone(), router);
    let router = MediaServiceExt::register(peer.clone(), router);
    let router = PlaybackServiceExt::register(peer.clone(), router);
    let bound = Server::bind("127.0.0.1:0").await.unwrap();
    let core_api_url = format!("http://{}", bound.local_addr().unwrap());
    *peer.relay_origin.lock().unwrap() = core_api_url.clone();
    tokio::spawn(async move { bound.serve(router).await.unwrap() });
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_origin = format!("http://{}", relay_listener.local_addr().unwrap());
    *peer.relay_origin.lock().unwrap() = relay_origin.clone();
    let relay_router = axum::Router::new()
        .route(
            "/media/streams/{ticket}",
            get(relay_stream).head(relay_stream),
        )
        .with_state(peer.clone());
    tokio::spawn(async move { axum::serve(relay_listener, relay_router).await.unwrap() });
    let app = build_router(WebdavBridgeConfig {
        core_api_url,
        media_relay_url: Some(format!("{relay_origin}/media")),
        ..Default::default()
    })
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, peer)
}

fn parse_range(raw: &str, total: usize) -> Option<(usize, usize)> {
    let spec = raw.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    let start: usize = start_s.parse().ok()?;
    let end: usize = if end_s.is_empty() {
        total.checked_sub(1)?
    } else {
        end_s.parse::<usize>().ok()?.min(total.checked_sub(1)?)
    };
    (start <= end && start < total).then_some((start, end))
}

async fn relay_stream(
    State(peer): State<Arc<Peer>>,
    Path(ticket): Path<String>,
    headers: HeaderMap,
) -> HttpResponse {
    let Some(session_id) = ticket.strip_prefix("ticket-") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if peer.revoked.lock().unwrap().contains(session_id) {
        return StatusCode::GONE.into_response();
    }
    let total = RELAY_PAYLOAD.len();
    if let Some(range) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        let Some((start, end)) = parse_range(range, total) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(CONTENT_RANGE, format!("bytes */{total}"))],
            )
                .into_response();
        };
        let slice = RELAY_PAYLOAD[start..=end].to_vec();
        let mut resp = (StatusCode::PARTIAL_CONTENT, slice).into_response();
        let h = resp.headers_mut();
        h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        h.insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")).unwrap(),
        );
        h.insert(
            CONTENT_LENGTH,
            HeaderValue::from_str(&(end - start + 1).to_string()).unwrap(),
        );
        h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
        return resp;
    }
    let mut resp = (StatusCode::OK, RELAY_PAYLOAD.to_vec()).into_response();
    let h = resp.headers_mut();
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&total.to_string()).unwrap(),
    );
    h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    resp
}

macro_rules! unsupported_rpc {
    ($method:ident, $request:ident, $response:ident) => {
        async fn $method<'a>(
            &'a self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, suyori_contracts::suyori::api::v1::$request>,
        ) -> ServiceResult<
            impl Encodable<suyori_contracts::suyori::api::v1::$response> + Send + use<'a>,
        > {
            Err::<Response<suyori_contracts::suyori::api::v1::$response>, _>(
                ConnectError::unimplemented(stringify!($method)),
            )
        }
    };
}
impl AuthService for Peer {
    async fn list_auth_providers<'a>(
        &'a self,
        _ctx: RequestContext,
        _: ServiceRequest<'_, ListAuthProvidersRequest>,
    ) -> ServiceResult<impl Encodable<ListAuthProvidersResponse> + Send + use<'a>> {
        Ok(Response::new(ListAuthProvidersResponse::default()))
    }
    unsupported_rpc!(begin_login, BeginLoginRequest, BeginLoginResponse);
    unsupported_rpc!(finish_login, FinishLoginRequest, FinishLoginResponse);
    unsupported_rpc!(
        begin_device_login,
        BeginDeviceLoginRequest,
        BeginDeviceLoginResponse
    );
    unsupported_rpc!(
        poll_device_login,
        PollDeviceLoginRequest,
        PollDeviceLoginResponse
    );
    unsupported_rpc!(
        refresh_session,
        RefreshSessionRequest,
        RefreshSessionResponse
    );
    unsupported_rpc!(logout, LogoutRequest, LogoutResponse);
    unsupported_rpc!(
        get_current_user,
        GetCurrentUserRequest,
        GetCurrentUserResponse
    );
}

impl ProfileService for Peer {
    async fn list_profiles<'a>(
        &'a self,
        ctx: RequestContext,
        _: ServiceRequest<'_, ListProfilesRequest>,
    ) -> ServiceResult<impl Encodable<ListProfilesResponse> + Send + use<'a>> {
        if ctx
            .header(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            != Some("Bearer test-session")
        {
            return Err(ConnectError::unauthenticated("private upstream error"));
        }
        Ok(Response::new(ListProfilesResponse {
            profiles: vec![Profile {
                profile_id: PROFILE.into(),
                is_default: true,
                ..Default::default()
            }],
            ..Default::default()
        }))
    }
    unsupported_rpc!(create_profile, CreateProfileRequest, CreateProfileResponse);
    unsupported_rpc!(update_profile, UpdateProfileRequest, UpdateProfileResponse);
    unsupported_rpc!(delete_profile, DeleteProfileRequest, DeleteProfileResponse);
    unsupported_rpc!(
        update_playback_preferences,
        UpdatePlaybackPreferencesRequest,
        UpdatePlaybackPreferencesResponse
    );
    unsupported_rpc!(
        start_profile_tracker_o_auth,
        StartProfileTrackerOAuthRequest,
        StartProfileTrackerOAuthResponse
    );
    unsupported_rpc!(
        complete_profile_tracker_o_auth,
        CompleteProfileTrackerOAuthRequest,
        CompleteProfileTrackerOAuthResponse
    );
    unsupported_rpc!(
        unlink_profile_tracker,
        UnlinkProfileTrackerRequest,
        UnlinkProfileTrackerResponse
    );
}

fn canonical(id: &str, title: &str, domain: MediaDomain) -> CanonicalMedia {
    let reference = CanonicalRef {
        canonical_id: id.into(),
        domain: domain.into(),
        ..Default::default()
    };
    CanonicalMedia {
        r#ref: Some(reference.clone()).into(),
        metadata: Some(MediaMetadata {
            domain: domain.into(),
            titles: vec![LocalizedText {
                value: title.into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .into(),
        profile_entry: Some(LibraryEntry {
            media: Some(reference).into(),
            profile_id: PROFILE.into(),
            ..Default::default()
        })
        .into(),
        ..Default::default()
    }
}

impl LibraryService for Peer {
    async fn list_library_entries<'a>(
        &'a self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ListLibraryEntriesRequest>,
    ) -> ServiceResult<impl Encodable<ListLibraryEntriesResponse> + Send + use<'a>> {
        let r = req.to_owned_message();
        assert!(ctx.header(http::header::AUTHORIZATION).is_some());
        assert_eq!(r.profile_id, PROFILE);
        assert_eq!(r.page.page_size, 100);
        assert!(r.include_media);
        let domain = r.domain.unwrap().as_known().unwrap();
        let (start, next) = match r.page.page_token.as_str() {
            "" => (0, "page2"),
            "page2" => (
                100,
                if self.mode.load(Ordering::Relaxed) == 3 {
                    "page2"
                } else {
                    "page3"
                },
            ),
            "page3" => (200, ""),
            _ => panic!("invalid pagination"),
        };
        let media: Vec<_> = (start..(start + 100).min(201))
            .map(|n| {
                if n == 200 {
                    canonical(MOVIE, "雪 & Rain", domain)
                } else {
                    canonical(&format!("01950000-0000-7000-8001-{n:012}"), "Film", domain)
                }
            })
            .collect();
        Ok(Response::new(ListLibraryEntriesResponse {
            entries: media
                .iter()
                .map(|m| m.profile_entry.clone().into_option().unwrap())
                .collect(),
            media,
            page: Some(PageResponse {
                next_page_token: next.into(),
                ..Default::default()
            })
            .into(),
            ..Default::default()
        }))
    }
    unsupported_rpc!(
        get_library_entry,
        GetLibraryEntryRequest,
        GetLibraryEntryResponse
    );
    unsupported_rpc!(
        update_library_entry,
        UpdateLibraryEntryRequest,
        UpdateLibraryEntryResponse
    );
    unsupported_rpc!(
        delete_library_entry,
        DeleteLibraryEntryRequest,
        DeleteLibraryEntryResponse
    );
    unsupported_rpc!(
        mark_episode_watched,
        MarkEpisodeWatchedRequest,
        MarkEpisodeWatchedResponse
    );
    unsupported_rpc!(
        list_sync_conflicts,
        ListSyncConflictsRequest,
        ListSyncConflictsResponse
    );
    unsupported_rpc!(
        resolve_sync_conflict,
        ResolveSyncConflictRequest,
        ResolveSyncConflictResponse
    );
    unsupported_rpc!(
        trigger_library_sync,
        TriggerLibrarySyncRequest,
        TriggerLibrarySyncResponse
    );
}

impl MediaService for Peer {
    async fn get_media<'a>(
        &'a self,
        _: RequestContext,
        request: ServiceRequest<'_, GetMediaRequest>,
    ) -> ServiceResult<impl Encodable<GetMediaResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        assert_eq!(req.profile_id, PROFILE);
        let show = req.canonical_media_id == SHOW;
        let mut media = if show {
            canonical(SHOW, "Show", MediaDomain::MEDIA_DOMAIN_SHOW)
        } else {
            canonical(MOVIE, "雪 & Rain", MediaDomain::MEDIA_DOMAIN_MOVIE)
        };
        if self.mode.load(Ordering::Relaxed) == 4 {
            media.profile_entry = Default::default();
        }
        let episodes = if show {
            vec![EpisodeMetadata {
                episode_ref: Some(EpisodeRef {
                    canonical_media_id: SHOW.into(),
                    canonical_episode_id: EP.into(),
                    season_number: Some(1),
                    episode_number: Some(2),
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            }]
        } else {
            Vec::new()
        };
        let file = MediaFile {
            option_id: "selection".to_owned(),
            container: "mp4".into(),
            canonical_episode_id: show.then_some(EP.to_string()),
            size_bytes: 4_294_967_297,
            modified_at: Some(Timestamp {
                seconds: 1_767_225_600,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        let inventory = req.file_client.as_option().map(|client| {
            assert!(!client.supports_custom_headers);
            MediaFileInventory {
                files: vec![file],
                ..Default::default()
            }
        });
        Ok(Response::new(GetMediaResponse {
            media: Some(media).into(),
            episodes,
            file_inventory: inventory.into(),
            ..Default::default()
        }))
    }
    unsupported_rpc!(
        get_airing_schedule,
        GetAiringScheduleRequest,
        GetAiringScheduleResponse
    );
    unsupported_rpc!(search_media, SearchMediaRequest, SearchMediaResponse);
}

mod playback;
