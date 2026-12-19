use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::{Method, StatusCode};
use suyori_bridge_webdav::{WebdavBridgeConfig, build_router};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, Router as ConnectRouter, Server,
    ServiceRequest, ServiceResult,
};
use suyori_contracts::suyori::api::v1::{
    CanonicalMedia, GetMediaRequest, GetMediaResponse, MediaService, MediaServiceExt,
    PlaybackService, PlaybackServiceExt, ReportPlaybackProgressRequest,
    ReportPlaybackProgressResponse, ResolvePlaybackRequest, ResolvePlaybackResponse,
    SearchMediaRequest, SearchMediaResponse,
};
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, DeliveryMode, EpisodeKind, EpisodeRef, HdrProfile, LocalizedText, MediaDomain,
};
use suyori_contracts::suyori::plugin::v1::{EpisodeMetadata, MediaMetadata, MediaStreamDescriptor};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, oneshot};

const ANIME_ID: &str = "01950000-0000-7000-8000-000000000010";
const ANIME_EP1_ID: &str = "01950000-0000-7000-8000-000000000110";
const SHOW_ID: &str = "01950000-0000-7000-8000-000000000020";
const SHOW_EP1_ID: &str = "01950000-0000-7000-8000-000000000120";
const MOVIE_ID: &str = "01950000-0000-7000-8000-000000000030";

const ANIME_STREAM_URL: &str = "https://cdn.example.test/anime/frieren-ep01.mkv?token=abc";
const MOVIE_STREAM_URL: &str = "https://cdn.example.test/movies/arrival.mkv?token=xyz";

#[derive(Default)]
struct MockCoreState {
    resolved: Mutex<Vec<ResolvePlaybackRequest>>,
}

#[derive(Clone)]
struct MockCoreApi {
    state: Arc<MockCoreState>,
}

impl MockCoreApi {
    fn sample_anime() -> CanonicalMedia {
        CanonicalMedia {
            r#ref: MessageField::some(CanonicalRef {
                canonical_id: ANIME_ID.into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                ..Default::default()
            }),
            metadata: MessageField::some(MediaMetadata {
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                titles: vec![LocalizedText {
                    language: "en".into(),
                    value: "Spice & Wolf".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn sample_show() -> CanonicalMedia {
        CanonicalMedia {
            r#ref: MessageField::some(CanonicalRef {
                canonical_id: SHOW_ID.into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_SHOW),
                ..Default::default()
            }),
            metadata: MessageField::some(MediaMetadata {
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_SHOW),
                titles: vec![LocalizedText {
                    language: "en".into(),
                    value: "Andor".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn sample_movie() -> CanonicalMedia {
        CanonicalMedia {
            r#ref: MessageField::some(CanonicalRef {
                canonical_id: MOVIE_ID.into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
                ..Default::default()
            }),
            metadata: MessageField::some(MediaMetadata {
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_MOVIE),
                titles: vec![LocalizedText {
                    language: "en".into(),
                    value: "Arrival".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

// Keep unused methods explicit when extending the public API exercised by this fixture.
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

impl MediaService for MockCoreApi {
    async fn get_media<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetMediaRequest>,
    ) -> ServiceResult<impl Encodable<GetMediaResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        match req.canonical_media_id.as_str() {
            ANIME_ID => Ok(Response::new(GetMediaResponse {
                media: MessageField::some(Self::sample_anime()),
                episodes: vec![EpisodeMetadata {
                    episode_ref: MessageField::some(EpisodeRef {
                        canonical_episode_id: ANIME_EP1_ID.into(),
                        canonical_media_id: ANIME_ID.into(),
                        kind: EnumValue::from(EpisodeKind::EPISODE_KIND_REGULAR),
                        season_number: None,
                        episode_number: 1,
                        absolute_number: Some(1),
                        ..Default::default()
                    }),
                    titles: vec![LocalizedText {
                        language: "en".into(),
                        value: "Wolf & Best Clothes".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })),
            SHOW_ID => Ok(Response::new(GetMediaResponse {
                media: MessageField::some(Self::sample_show()),
                episodes: vec![EpisodeMetadata {
                    episode_ref: MessageField::some(EpisodeRef {
                        canonical_episode_id: SHOW_EP1_ID.into(),
                        canonical_media_id: SHOW_ID.into(),
                        kind: EnumValue::from(EpisodeKind::EPISODE_KIND_REGULAR),
                        season_number: Some(1),
                        episode_number: 1,
                        ..Default::default()
                    }),
                    titles: vec![LocalizedText {
                        language: "en".into(),
                        value: "Kassa".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })),
            MOVIE_ID => Ok(Response::new(GetMediaResponse {
                media: MessageField::some(Self::sample_movie()),
                episodes: Vec::new(),
                ..Default::default()
            })),
            _ => Err(ConnectError::not_found("media not found")),
        }
    }

    async fn search_media<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SearchMediaRequest>,
    ) -> ServiceResult<impl Encodable<SearchMediaResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        let all = vec![
            Self::sample_anime(),
            Self::sample_show(),
            Self::sample_movie(),
        ];
        let q = req.query.trim().to_ascii_lowercase();
        let items: Vec<CanonicalMedia> = all
            .into_iter()
            .filter(|m| {
                let domain_ok = match req.domain {
                    Some(d) => m.r#ref.as_option().is_some_and(|r| r.domain == d),
                    None => true,
                };
                let query_ok = q.is_empty()
                    || m.metadata.as_option().is_some_and(|meta| {
                        meta.titles
                            .iter()
                            .any(|t| t.value.to_ascii_lowercase().contains(&q))
                    });
                domain_ok && query_ok
            })
            .collect();

        Ok(Response::new(SearchMediaResponse {
            items,
            ..Default::default()
        }))
    }
}

impl PlaybackService for MockCoreApi {
    unsupported_rpc!(fetch_subtitle, FetchSubtitleRequest, FetchSubtitleResponse);
    unsupported_rpc!(
        stop_playback_session,
        StopPlaybackSessionRequest,
        StopPlaybackSessionResponse
    );

    async fn resolve_playback<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, ResolvePlaybackRequest>,
    ) -> ServiceResult<impl Encodable<ResolvePlaybackResponse> + Send + use<'a>> {
        let req = request.to_owned_message();
        self.state.resolved.lock().await.push(req.clone());

        let url = match (
            req.canonical_media_id.as_str(),
            req.canonical_episode_id.as_deref(),
        ) {
            (ANIME_ID, Some(ANIME_EP1_ID)) => ANIME_STREAM_URL,
            (MOVIE_ID, None) => MOVIE_STREAM_URL,
            _ => return Err(ConnectError::not_found("stream not found")),
        };

        Ok(Response::new(ResolvePlaybackResponse {
            primary_stream: MessageField::some(MediaStreamDescriptor {
                session_id: "dav-session-1".into(),
                delivery_mode: EnumValue::from(DeliveryMode::DELIVERY_MODE_DIRECT_REDIRECT),
                stream_url: url.into(),
                container: "mkv".into(),
                video_codec: "hevc".into(),
                audio_codec: "flac".into(),
                hdr_profile: EnumValue::from(HdrProfile::HDR_PROFILE_SDR),
                width: 1920,
                height: 1080,
                size_bytes: 2_000_000_000,
                supports_byte_range: true,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn report_playback_progress<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, ReportPlaybackProgressRequest>,
    ) -> ServiceResult<impl Encodable<ReportPlaybackProgressResponse> + Send + use<'a>> {
        Err::<Response<ReportPlaybackProgressResponse>, _>(ConnectError::unimplemented(
            "not used by read-only WebDAV bridge",
        ))
    }
}

/// Parse an RFC 4918 `<D:multistatus>` XML document and return all `<D:href>` values.
fn extract_dav_hrefs(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut in_href = false;
    let mut hrefs = Vec::new();
    let mut saw_multistatus = false;

    loop {
        match reader.read_event().expect("valid XML event") {
            Event::Start(e) => {
                let name = e.name();
                let name_str: &str = name.as_ref();
                if name_str.ends_with("multistatus") {
                    saw_multistatus = true;
                } else if name_str.ends_with("href") {
                    in_href = true;
                }
            }
            Event::End(e) => {
                let name = e.name();
                let name_str: &str = name.as_ref();
                if name_str.ends_with("href") {
                    in_href = false;
                }
            }
            Event::Text(t) if in_href => {
                hrefs.push(t.into_inner().into_owned());
            }
            Event::Eof => break,
            _ => {}
        }
    }

    assert!(saw_multistatus, "XML must contain DAV multistatus root");
    hrefs
}

#[tokio::test]
async fn end_to_end_webdav_bridge_over_loopback_connectrpc() {
    // 1. Spawn mock Suyori Core ConnectRPC Public API server on loopback TCP.
    let core_state = Arc::new(MockCoreState::default());
    let mock_api = Arc::new(MockCoreApi {
        state: core_state.clone(),
    });
    let connect_router = MediaServiceExt::register(mock_api.clone(), ConnectRouter::new());
    let connect_router = PlaybackServiceExt::register(mock_api, connect_router);

    let bound_core = Server::bind("127.0.0.1:0").await.expect("bind mock core");
    let core_addr = bound_core.local_addr().expect("core local addr");
    let (core_shutdown_tx, core_shutdown_rx) = oneshot::channel::<()>();
    let core_task = tokio::spawn(async move {
        let _ = bound_core
            .serve_with_graceful_shutdown(connect_router, async move {
                let _ = core_shutdown_rx.await;
            })
            .await;
    });

    // 2. Spawn stateless bridge-webdav HTTP server on loopback TCP.
    let cfg = WebdavBridgeConfig {
        core_api_url: format!("http://{core_addr}"),
        profile_id: "profile-dav".into(),
        ..WebdavBridgeConfig::default()
    };
    let app = build_router(cfg).expect("build webdav router");
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind webdav listener");
    let bridge_addr = listener.local_addr().expect("bridge local addr");
    let (bridge_shutdown_tx, bridge_shutdown_rx) = oneshot::channel::<()>();
    let bridge_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = bridge_shutdown_rx.await;
            })
            .await;
    });

    let base_url = format!("http://{bridge_addr}");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("build reqwest client");
    let propfind = Method::from_bytes(b"PROPFIND").expect("valid PROPFIND method");

    // 3. OPTIONS / -> DAV: 1 & Allow: OPTIONS, PROPFIND, HEAD, GET
    let opt_resp = http
        .request(Method::OPTIONS, format!("{base_url}/"))
        .send()
        .await
        .expect("OPTIONS /");
    assert_eq!(opt_resp.status(), StatusCode::OK);
    assert_eq!(
        opt_resp.headers().get("dav").and_then(|v| v.to_str().ok()),
        Some("1")
    );
    assert_eq!(
        opt_resp
            .headers()
            .get(reqwest::header::ALLOW)
            .and_then(|v| v.to_str().ok()),
        Some("OPTIONS, PROPFIND, HEAD, GET")
    );

    // 4. PROPFIND / Depth: 0 -> root only
    let root_d0 = http
        .request(propfind.clone(), format!("{base_url}/"))
        .header("Depth", "0")
        .send()
        .await
        .expect("PROPFIND / Depth: 0");
    assert_eq!(root_d0.status(), StatusCode::MULTI_STATUS);
    let root_d0_xml = root_d0.text().await.expect("root depth 0 body");
    assert_eq!(extract_dav_hrefs(&root_d0_xml), vec!["/"]);

    // 5. PROPFIND / Depth: 1 -> /, /Anime/, /Shows/, /Movies/
    let root_d1 = http
        .request(propfind.clone(), format!("{base_url}/"))
        .header("Depth", "1")
        .send()
        .await
        .expect("PROPFIND / Depth: 1");
    assert_eq!(root_d1.status(), StatusCode::MULTI_STATUS);
    let root_d1_xml = root_d1.text().await.expect("root depth 1 body");
    assert!(root_d1_xml.contains("xmlns:D=\"DAV:\""));
    assert_eq!(
        extract_dav_hrefs(&root_d1_xml),
        vec!["/", "/Anime/", "/Shows/", "/Movies/"]
    );

    // 6. PROPFIND /Anime/ Depth: 1 -> canonical titles (properly XML-escaped & percent-encoded!)
    let anime_dir = http
        .request(propfind.clone(), format!("{base_url}/Anime/"))
        .header("Depth", "1")
        .send()
        .await
        .expect("PROPFIND /Anime/");
    assert_eq!(anime_dir.status(), StatusCode::MULTI_STATUS);
    let anime_xml = anime_dir.text().await.expect("anime dir XML");
    assert!(
        anime_xml.contains("Spice &amp; Wolf"),
        "ampersands must be XML-escaped"
    );
    let anime_hrefs = extract_dav_hrefs(&anime_xml);
    assert_eq!(anime_hrefs.len(), 2);
    assert_eq!(anime_hrefs[0], "/Anime/");
    let title_href = &anime_hrefs[1];
    assert!(title_href.starts_with("/Anime/Spice"));
    assert!(title_href.ends_with('/'));

    // 7. PROPFIND on canonical title directory -> episode files
    let title_resp = http
        .request(propfind.clone(), format!("{base_url}{title_href}"))
        .header("Depth", "1")
        .send()
        .await
        .expect("PROPFIND title dir");
    assert_eq!(title_resp.status(), StatusCode::MULTI_STATUS);
    let title_xml = title_resp.text().await.expect("title dir XML");
    let ep_hrefs = extract_dav_hrefs(&title_xml);
    assert_eq!(ep_hrefs.len(), 2);
    let ep_file_href = &ep_hrefs[1];
    assert!(ep_file_href.ends_with(".mkv"));

    // 8. GET and HEAD on episode file -> HTTP 307 Temporary Redirect to direct stream URL!
    let get_ep = http
        .get(format!("{base_url}{ep_file_href}"))
        .send()
        .await
        .expect("GET episode file");
    assert_eq!(get_ep.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        get_ep
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some(ANIME_STREAM_URL)
    );

    let head_ep = http
        .head(format!("{base_url}{ep_file_href}"))
        .send()
        .await
        .expect("HEAD episode file");
    assert_eq!(head_ep.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        head_ep
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some(ANIME_STREAM_URL)
    );

    // 9. PROPFIND /Movies/ -> Movie directory -> Movie file -> GET 307 Redirect
    let movies_xml = http
        .request(propfind.clone(), format!("{base_url}/Movies/"))
        .header("Depth", "1")
        .send()
        .await
        .expect("PROPFIND /Movies/")
        .text()
        .await
        .expect("movies xml");
    let movie_dir_href = &extract_dav_hrefs(&movies_xml)[1];
    let movie_files_xml = http
        .request(propfind.clone(), format!("{base_url}{movie_dir_href}"))
        .header("Depth", "1")
        .send()
        .await
        .expect("PROPFIND movie dir")
        .text()
        .await
        .expect("movie files xml");
    let movie_file_href = &extract_dav_hrefs(&movie_files_xml)[1];
    let get_movie = http
        .get(format!("{base_url}{movie_file_href}"))
        .send()
        .await
        .expect("GET movie file");
    assert_eq!(get_movie.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        get_movie
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some(MOVIE_STREAM_URL)
    );

    // 10. Safety checks: Depth: infinity -> 403 Forbidden; PUT -> 405 Method Not Allowed
    let inf_resp = http
        .request(propfind, format!("{base_url}/"))
        .header("Depth", "infinity")
        .send()
        .await
        .expect("PROPFIND Depth: infinity");
    assert_eq!(inf_resp.status(), StatusCode::FORBIDDEN);

    let put_resp = http
        .put(format!("{base_url}/Anime/upload.mkv"))
        .send()
        .await
        .expect("PUT rejected");
    assert_eq!(put_resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    // Verify ConnectRPC received exact canonical_media_id + canonical_episode_id
    {
        let resolved = core_state.resolved.lock().await;
        assert_eq!(resolved.len(), 3);
        assert_eq!(resolved[0].canonical_media_id, ANIME_ID);
        assert_eq!(
            resolved[0].canonical_episode_id.as_deref(),
            Some(ANIME_EP1_ID)
        );
        assert_eq!(resolved[2].canonical_media_id, MOVIE_ID);
        assert_eq!(resolved[2].canonical_episode_id, None);
    }

    let _ = bridge_shutdown_tx.send(());
    let _ = core_shutdown_tx.send(());
    let _ = bridge_task.await;
    let _ = core_task.await;
}

#[test]
fn xml_escaping_and_href_percent_encoding_are_rfc_compliant() {
    let href = suyori_bridge_webdav::xml::encode_href(
        &[
            "Anime",
            "Spice & Wolf [01950000-0000-7000-8000-000000000010]",
        ],
        true,
    );
    assert_eq!(
        href,
        "/Anime/Spice%20%26%20Wolf%20%5B01950000-0000-7000-8000-000000000010%5D/"
    );

    let xml =
        suyori_bridge_webdav::xml::render_multistatus(&[suyori_bridge_webdav::xml::DavResource {
            href: href.clone(),
            display_name: "Spice & Wolf <2024> \"Remake\"".into(),
            is_collection: true,
            content_type: None,
            content_length: None,
            etag: Some("\"etag-1\"".into()),
        }]);
    assert!(xml.contains("Spice &amp; Wolf &lt;2024&gt; &quot;Remake&quot;"));
    assert_eq!(extract_dav_hrefs(&xml), vec![href]);
}

#[test]
fn bearer_token_file_loads_and_redacts_debug() {
    let tmp = tempfile::NamedTempFile::new().expect("create temp secret file");
    std::fs::write(tmp.path(), "webdav-secret-token\n").expect("write token");
    let uri = format!("file://{}", tmp.path().display());
    let secret = suyori_plugin_sdk::read_secret_file(&uri).expect("read file:// token");
    let cfg = WebdavBridgeConfig {
        bearer_token: Some(secret),
        ..WebdavBridgeConfig::default()
    };
    let debug_repr = format!("{cfg:?}");
    assert!(!debug_repr.contains("webdav-secret-token"));
    assert!(debug_repr.contains("REDACTED"));
}
