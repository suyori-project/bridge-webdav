//! RFC 4918 `DAV:` XML `<multistatus>` serialization and path escaping helpers.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// RFC 3986 path-segment percent-encoding set preserving safe unreserved filename characters.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Resource entry rendered as a `<D:response>` inside a WebDAV `<D:multistatus>` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DavResource {
    /// Percent-encoded absolute URI path (`<D:href>`), ending with `/` for collections.
    pub href: String,
    /// Human-readable display name (`<D:displayname>`).
    pub display_name: String,
    /// True for WebDAV collection directories, false for virtual media files.
    pub is_collection: bool,
    /// Optional MIME content type (`<D:getcontenttype>`) for files.
    pub content_type: Option<String>,
    /// Optional content length in bytes (`<D:getcontentlength>`) for files.
    pub content_length: Option<u64>,
    /// Optional entity tag (`<D:getetag>`).
    pub etag: Option<String>,
}

/// Percent-encode each segment of a virtual path into an RFC 3986 `<D:href>` value.
pub fn encode_href(segments: &[&str], is_collection: bool) -> String {
    if segments.is_empty() {
        return "/".to_owned();
    }
    let mut href = String::new();
    for seg in segments {
        href.push('/');
        href.push_str(&utf8_percent_encode(seg, PATH_SEGMENT_ENCODE_SET).to_string());
    }
    if is_collection {
        href.push('/');
    }
    href
}

/// Escape text content for safe embedding inside XML elements.
pub fn xml_escape(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Render a list of [`DavResource`] entries as a valid RFC 4918 `DAV:` XML `<D:multistatus>` document.
pub fn render_multistatus(resources: &[DavResource]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">\n",
    );

    for res in resources {
        out.push_str("  <D:response>\n");
        out.push_str("    <D:href>");
        out.push_str(&xml_escape(&res.href));
        out.push_str("</D:href>\n");
        out.push_str("    <D:propstat>\n");
        out.push_str("      <D:prop>\n");
        out.push_str("        <D:displayname>");
        out.push_str(&xml_escape(&res.display_name));
        out.push_str("</D:displayname>\n");
        if res.is_collection {
            out.push_str("        <D:resourcetype><D:collection/></D:resourcetype>\n");
        } else {
            out.push_str("        <D:resourcetype/>\n");
        }
        if let Some(ct) = &res.content_type {
            out.push_str("        <D:getcontenttype>");
            out.push_str(&xml_escape(ct));
            out.push_str("</D:getcontenttype>\n");
        }
        if let Some(len) = res.content_length {
            out.push_str("        <D:getcontentlength>");
            out.push_str(&len.to_string());
            out.push_str("</D:getcontentlength>\n");
        }
        if let Some(etag) = &res.etag {
            out.push_str("        <D:getetag>");
            out.push_str(&xml_escape(etag));
            out.push_str("</D:getetag>\n");
        }
        out.push_str("      </D:prop>\n");
        out.push_str("      <D:status>HTTP/1.1 200 OK</D:status>\n");
        out.push_str("    </D:propstat>\n");
        out.push_str("  </D:response>\n");
    }

    out.push_str("</D:multistatus>\n");
    out
}

/// Render an RFC 4918 `403 Forbidden` XML body for rejected `Depth: infinity` requests.
pub fn render_finite_depth_error() -> String {
    String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:error xmlns:D=\"DAV:\"><D:propfind-finite-depth/></D:error>\n",
    )
}
