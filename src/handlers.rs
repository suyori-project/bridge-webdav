//! Read-only DAV method dispatch. All library routes require a verified
//! session, even when a directory name can be computed locally.

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::State,
    response::{IntoResponse, Response},
    routing::any,
};
use http::{
    HeaderMap, HeaderValue, Method, Request, StatusCode,
    header::{ALLOW, CACHE_CONTROL, CONTENT_TYPE, WWW_AUTHENTICATE},
};
use suyori_contracts::connectrpc::{ConnectError, ErrorCode};

use crate::{
    client::{Api, Library},
    files,
    properties::Properties,
    xml::{self, Resource},
};

const METHODS: HeaderValue = HeaderValue::from_static("OPTIONS, PROPFIND, HEAD, GET");
const XML: HeaderValue = HeaderValue::from_static("application/xml; charset=utf-8");

pub(crate) fn router(api: Api) -> Router {
    Router::new().fallback(any(handle)).with_state(api)
}

#[derive(Debug)]
pub(crate) enum DavError {
    Login,
    Forbidden,
    Missing,
    Invalid,
    InfiniteDepth,
    TooLarge,
    Timeout,
    Upstream,
    Unavailable,
    Unsupported,
}

impl From<ConnectError> for DavError {
    fn from(e: ConnectError) -> Self {
        match e.code {
            ErrorCode::Unauthenticated => Self::Login,
            ErrorCode::PermissionDenied => Self::Forbidden,
            ErrorCode::InvalidArgument => Self::Invalid,
            ErrorCode::NotFound => Self::Missing,
            ErrorCode::DeadlineExceeded => Self::Timeout,
            ErrorCode::Unavailable | ErrorCode::ResourceExhausted => Self::Unavailable,
            _ => Self::Upstream,
        }
    }
}

impl IntoResponse for DavError {
    fn into_response(self) -> Response {
        match self {
            Self::Login => (
                StatusCode::UNAUTHORIZED,
                [(
                    WWW_AUTHENTICATE,
                    "Basic realm=\"Suyori\", charset=\"UTF-8\"",
                )],
            )
                .into_response(),
            Self::Forbidden => StatusCode::FORBIDDEN.into_response(),
            Self::Missing => StatusCode::NOT_FOUND.into_response(),
            Self::Invalid => StatusCode::BAD_REQUEST.into_response(),
            Self::InfiniteDepth => (
                StatusCode::FORBIDDEN,
                [(CONTENT_TYPE, XML)],
                r#"<D:error xmlns:D="DAV:"><D:propfind-finite-depth/></D:error>"#,
            )
                .into_response(),
            Self::TooLarge => StatusCode::INSUFFICIENT_STORAGE.into_response(),
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT.into_response(),
            Self::Upstream => StatusCode::BAD_GATEWAY.into_response(),
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE.into_response(),
            Self::Unsupported => {
                (StatusCode::METHOD_NOT_ALLOWED, [(ALLOW, METHODS)]).into_response()
            }
        }
    }
}

fn children(headers: &HeaderMap) -> Result<bool, DavError> {
    let mut depth = headers.get_all("depth").iter();
    let first = depth.next();
    if depth.next().is_some() {
        return Err(DavError::Invalid);
    }
    match first.map(|v| v.as_bytes()) {
        Some(b"0") => Ok(false),
        Some(b"1") => Ok(true),
        None | Some(b"infinity") => Err(DavError::InfiniteDepth),
        _ => Err(DavError::Invalid),
    }
}

async fn handle(State(api): State<Api>, req: Request<Body>) -> Response {
    let mut result = match dispatch(api, req).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    };
    result
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    result
}

async fn dispatch(api: Api, req: Request<Body>) -> Result<Response, DavError> {
    let (head, body) = req.into_parts();
    let method = head.method;
    if method == Method::OPTIONS {
        let mut response = StatusCode::OK.into_response();
        let headers = response.headers_mut();
        headers.insert("dav", HeaderValue::from_static("1"));
        headers.insert("ms-author-via", HeaderValue::from_static("DAV"));
        headers.insert(ALLOW, METHODS);
        return Ok(response);
    }
    if !matches!(method.as_str(), "PROPFIND" | "GET" | "HEAD") {
        return Err(DavError::Unsupported);
    }
    if head.uri.path() == "/healthz" && method != "PROPFIND" {
        return if api.healthy().await {
            Ok(StatusCode::OK.into_response())
        } else {
            Err(DavError::Unavailable)
        };
    }
    let api = api.authenticate(&head.headers).await?;
    let path = files::segments(head.uri.path())?;
    if path.len() == 3 && head.uri.path().ends_with('/') {
        return Err(DavError::Missing);
    }
    if method == "PROPFIND" {
        let depth = children(&head.headers)?;
        let data = match to_bytes(body, 16 * 1024).await {
            Ok(data) => data,
            Err(_) => return Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response()),
        };
        let props = Properties::parse(&data)?;
        let resources = properties(&api, &path, depth).await?;
        return Ok((
            StatusCode::MULTI_STATUS,
            [(CONTENT_TYPE, XML)],
            xml::render(&resources, &props)?,
        )
            .into_response());
    }
    let [domain, dir, filename] = path.as_slice() else {
        properties(&api, &path, false).await?;
        return if method == Method::HEAD {
            Ok(StatusCode::OK.into_response())
        } else {
            Err(DavError::Unsupported)
        };
    };
    let item = files::detail(&api, domain, dir, true).await?;
    let file = files::files(&item)?
        .into_iter()
        .find(|f| f.title == *filename)
        .ok_or(DavError::Missing)?;
    files::redirect(&api, &item.media.r#ref.canonical_id, &file).await
}

async fn properties(
    api: &Library,
    path: &[String],
    depth: bool,
) -> Result<Vec<Resource>, DavError> {
    match path {
        [] => {
            let mut result = vec![Resource::directory(&[])];
            if depth {
                result.extend(
                    files::DOMAINS
                        .iter()
                        .map(|(name, _)| Resource::directory(&[name])),
                );
            }
            Ok(result)
        }
        [name] => {
            let scope = files::domain(name)?;
            let mut result = vec![Resource::directory(&[name])];
            if depth {
                result.extend(files::directories(api, name, scope).await?);
            }
            Ok(result)
        }
        [name, dir] => {
            let item = files::detail(api, name, dir, depth).await?;
            let mut result = vec![Resource::directory(&[name, dir])];
            if depth {
                result.extend(
                    files::files(&item)?
                        .iter()
                        .map(|f| Resource::file(name, dir, f)),
                );
            }
            Ok(result)
        }
        [name, dir, file] => {
            let item = files::detail(api, name, dir, true).await?;
            let found = files::files(&item)?
                .into_iter()
                .find(|f| f.title == *file)
                .ok_or(DavError::Missing)?;
            Ok(vec![Resource::file(name, dir, &found)])
        }
        _ => Err(DavError::Missing),
    }
}
