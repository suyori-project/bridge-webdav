mod fixture;
use fixture::{MOVIE, OTHER, PROFILE, RELAY_PAYLOAD, start};
use reqwest::{Client, Method, RequestBuilder, StatusCode, redirect::Policy};
use std::sync::atomic::Ordering;
use suyori_bridge_webdav::{WebdavBridgeConfig, build_router};
use suyori_plugin_sdk::SecretString;

fn propfind(http: &Client, url: &str) -> RequestBuilder {
    http.request(Method::from_bytes(b"PROPFIND").unwrap(), url)
}

fn list(http: &Client, url: &str) -> RequestBuilder {
    propfind(http, url)
        .header("Depth", "1")
        .basic_auth(PROFILE, Some("test-session"))
}

fn hrefs(body: &str) -> Vec<String> {
    roxmltree::Document::parse(body)
        .unwrap()
        .descendants()
        .filter(|n| n.has_tag_name(("DAV:", "href")))
        .map(|n| n.text().unwrap().to_string())
        .collect()
}

#[test]
fn tls_is_mandatory_except_for_numeric_loopback() {
    for origin in [
        "http://example.org",
        "http://localhost:8080",
        "https://a:b@example.org",
        "https://example.org/?a=b",
        "ftp://example.org",
        "https://example.org/extra",
    ] {
        assert!(
            build_router(WebdavBridgeConfig {
                core_api_url: origin.into(),
                ..Default::default()
            })
            .is_err()
        );
    }
    assert!(
        build_router(WebdavBridgeConfig {
            core_api_url: "https://example.org".into(),
            core_ca: Some(SecretString::new("bad certificate")),
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        build_router(WebdavBridgeConfig {
            core_api_url: "https://api.example.org".into(),
            ..Default::default()
        })
        .is_ok()
    );
}

#[tokio::test]
async fn authentication_is_per_request_even_for_static_directories() {
    let (base, _) = start().await;
    let http = Client::new();
    let opt = http.request(Method::OPTIONS, &base).send().await.unwrap();
    assert_eq!(opt.headers()["dav"], "1");
    assert_eq!(opt.headers()["allow"], "OPTIONS, PROPFIND, HEAD, GET");
    assert!(
        http.get(format!("{base}/healthz"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    for req in [
        propfind(&http, &base),
        propfind(&http, &base).header("Authorization", "Basic ^_^"),
        propfind(&http, &base).basic_auth("profile", Some("test-session")),
        propfind(&http, &base).basic_auth(PROFILE, Some("expired")),
        propfind(&http, &base).bearer_auth("test-session"),
        propfind(&http, &base)
            .basic_auth(PROFILE, Some("test-session"))
            .header("Authorization", "Basic bad"),
    ] {
        let resp = req.header("Depth", "0").send().await.unwrap();
        assert_eq!(resp.status(), 401);
        assert!(
            resp.headers()["www-authenticate"]
                .to_str()
                .unwrap()
                .starts_with("Basic realm=")
        );
        assert!(!resp.text().await.unwrap().contains("private upstream"));
    }
    let denied = propfind(&http, &base)
        .basic_auth(OTHER, Some("test-session"))
        .header("Depth", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);
    let root = propfind(&http, &base)
        .basic_auth("default", Some("test-session"))
        .header("Depth", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(root.status(), 207);
    assert_eq!(hrefs(&root.text().await.unwrap()), ["/"]);
    let root = list(&http, &base).send().await.unwrap();
    assert_eq!(root.status(), 207);
    assert_eq!(
        hrefs(&root.text().await.unwrap()),
        ["/", "/Anime/", "/Shows/", "/Movies/"]
    );
    assert_eq!(http.get(&base).send().await.unwrap().status(), 401);
}

#[tokio::test]
async fn parses_finite_depth_and_selects_properties_by_namespace() {
    let (base, _) = start().await;
    let http = Client::new();
    for method in [
        "PUT",
        "DELETE",
        "MKCOL",
        "PROPPATCH",
        "MOVE",
        "COPY",
        "LOCK",
    ] {
        let resp = http
            .request(Method::from_bytes(method.as_bytes()).unwrap(), &base)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 405);
    }
    for depth in [None, Some("infinity")] {
        let req = propfind(&http, &base).basic_auth(PROFILE, Some("test-session"));
        let req = if let Some(d) = depth {
            req.header("Depth", d)
        } else {
            req
        };
        let rejected = req.send().await.unwrap();
        assert_eq!(rejected.status(), 403);
        assert!(
            rejected
                .text()
                .await
                .unwrap()
                .contains("propfind-finite-depth")
        );
    }
    let body = r#"<propfind xmlns="DAV:" xmlns:x="urn:test"><prop><displayname/><x:missing/><getcontentlength/></prop></propfind>"#;
    let reply = list(&http, &base)
        .body(body)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(reply.contains("200 OK") && reply.contains("404 Not Found"));
    assert!(!reply.contains("resourcetype"));
    assert!(
        roxmltree::Document::parse(&reply)
            .unwrap()
            .descendants()
            .any(|n| n.has_tag_name(("urn:test", "missing")))
    );
    let names = list(&http, &base)
        .body(r#"<propfind xmlns="DAV:"><propname/></propfind>"#)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(names.contains("<D:displayname/>"));
    for bad in [
        "<invalid/>",
        "<propfind>",
        "<!DOCTYPE xml [<!ENTITY x 'hi'>]><propfind xmlns='DAV:'><prop/></propfind>",
    ] {
        assert_eq!(
            list(&http, &base).body(bad).send().await.unwrap().status(),
            400
        );
    }
    assert_eq!(
        list(&http, &base)
            .body(vec![65u8; 16385])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        list(&http, &format!("{base}/Movies/..%2Fsecret"))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
}

#[tokio::test]
async fn all_pages_then_exact_metadata_and_no_playback_on_propfind() {
    let (base, state) = start().await;
    let http = Client::builder().redirect(Policy::none()).build().unwrap();
    let url = format!("{base}/Movies/");
    let body = list(&http, &url)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("雪 &amp; Rain"));
    let dirs = hrefs(&body);
    assert_eq!(dirs.len(), 202);
    let dir = dirs.last().unwrap();
    assert!(dir.contains(MOVIE) && dir.contains("%26"));
    let path = format!("{base}{dir}");
    let listing = list(&http, &path)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let href = hrefs(&listing)[1].clone();
    assert!(href.ends_with(".mp4"));
    assert!(listing.contains("<D:getcontentlength>4294967297</D:getcontentlength>"));
    assert!(
        listing.contains("<D:getlastmodified>Thu, 01 Jan 2026 00:00:00 GMT</D:getlastmodified>")
    );
    assert!(listing.contains("<D:getcontenttype>video/mp4</D:getcontenttype>"));
    let file = format!("{base}{href}");
    let observed = list(&http, &file)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(hrefs(&observed), [href]);
    assert_eq!(state.opens.load(Ordering::Relaxed), 0);
    for method in [Method::GET, Method::HEAD] {
        let resp = http
            .request(method, &file)
            .basic_auth(PROFILE, Some("test-session"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 307);
        assert_eq!(resp.headers()["location"], state.relay_stream_url());
        assert_eq!(resp.headers()["cache-control"], "private, no-store");
        assert!(resp.bytes().await.unwrap().is_empty());
    }
    assert_eq!(state.opens.load(Ordering::Relaxed), 2);
    // Real HTTP byte-range seeking through the authorized /media/ relay.
    let ranged = http
        .get(state.relay_stream_url())
        .header("Range", "bytes=0-15")
        .send()
        .await
        .unwrap();
    assert_eq!(ranged.status(), 206);
    assert_eq!(
        ranged.headers()["content-range"],
        format!("bytes 0-15/{}", RELAY_PAYLOAD.len())
    );
    assert_eq!(ranged.bytes().await.unwrap().as_ref(), &RELAY_PAYLOAD[..16]);
    assert_eq!(
        list(&http, &file.replace(".mp4", ".mkv"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        list(&http, &path.replace("/Movies/", "/Anime/"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    state.mode.store(3, Ordering::Relaxed);
    assert_eq!(list(&http, &url).send().await.unwrap().status(), 502);
    state.mode.store(4, Ordering::Relaxed);
    assert_eq!(list(&http, &path).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn episode_ids_are_preserved_and_rejected_streams_are_closed() {
    let (base, state) = start().await;
    let http = Client::builder().redirect(Policy::none()).build().unwrap();
    let path = format!("{base}/Shows/Show%20%5B{}%5D/", fixture::SHOW);
    let listing = list(&http, &path)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let href = hrefs(&listing)[1].clone();
    assert!(href.contains("S01E02") && href.contains(fixture::EP));
    let file = format!("{base}{href}");
    let get = || http.get(&file).basic_auth(PROFILE, Some("test-session"));
    assert_eq!(get().send().await.unwrap().status(), 307);
    // Root-relative /media/streams/... resolves onto the authorized relay origin.
    state.mode.store(10, Ordering::Relaxed);
    let rel = get().send().await.unwrap();
    assert_eq!(rel.status(), 307);
    assert_eq!(rel.headers()["location"], state.relay_stream_url());

    // Reject headers, file://, size mismatch, deprecated DIRECT_REDIRECT,
    // upstream CDN URLs, foreign origins, and traversal paths.
    let rejected_modes = [1, 2, 5, 6, 7, 8, 9];
    for mode in rejected_modes {
        state.mode.store(mode, Ordering::Relaxed);
        let resp = get().send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        assert!(resp.headers().get("location").is_none());
        assert!(resp.headers().get("x-private").is_none());
        assert!(!resp.text().await.unwrap().contains("unusable"));
    }
    assert_eq!(state.stops.load(Ordering::Relaxed), rejected_modes.len());
    // Stopped session's /media/ ticket is revoked.
    let revoked = http.get(state.relay_stream_url()).send().await.unwrap();
    assert_eq!(revoked.status(), StatusCode::GONE);
}

#[test]
fn refuses_insecure_media_relay_url() {
    for bad in [
        "http://example.org/media",
        "https://a:b@example.org/media",
        "https://example.org/media?a=b",
        "https://example.org/media/../other",
        "https://example.org/media/%2e%2e",
        "ftp://example.org/media",
    ] {
        assert!(
            build_router(WebdavBridgeConfig {
                media_relay_url: Some(bad.into()),
                ..Default::default()
            })
            .is_err()
        );
    }
}
