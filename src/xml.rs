//! Serialize DAV multistatus bodies without including storage paths or secrets.

use crate::files::File;
use crate::handlers::DavError;
use crate::properties::Properties;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// RFC 3986 path-segment percent-encoding set preserving safe unreserved filename characters.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(crate) struct Resource {
    href: String,
    name: String,
    file: Option<(&'static str, u64)>,
    modified: Option<String>,
}

impl Resource {
    pub(crate) fn directory(segments: &[&str]) -> Self {
        Self {
            href: encode_href(segments, true),
            name: segments.last().copied().unwrap_or("Suyori").into(),
            file: None,
            modified: None,
        }
    }
    pub(crate) fn file(root: &str, dir: &str, f: &File<'_>) -> Self {
        Self {
            href: encode_href(&[root, dir, &f.title], false),
            name: f.title.clone(),
            file: Some((f.mime, f.info.size_bytes)),
            modified: f.modified(),
        }
    }

    fn response(&self, props: &Properties) -> String {
        let mut values = vec![
            ("displayname", escape(&self.name)),
            (
                "resourcetype",
                if self.file.is_none() {
                    "<D:collection/>".to_owned()
                } else {
                    String::new()
                },
            ),
        ];
        if let Some((mime, len)) = self.file {
            values.push(("getcontenttype", mime.to_owned()));
            values.push(("getcontentlength", len.to_string()));
        }
        if let Some(date) = &self.modified {
            values.push(("getlastmodified", date.clone()));
        }
        let mut found = String::new();
        let mut missing = String::new();
        for (name, content) in &values {
            if matches!(props,Properties::Selected(names) if !names.iter().any(|key|key.dav()==Some(*name)))
            {
                continue;
            }
            if matches!(props, Properties::Names) || content.is_empty() {
                found.push_str(&format!("<D:{name}/>"));
            } else {
                found.push_str(&format!("<D:{name}>{content}</D:{name}>"));
            }
        }
        if let Properties::Selected(names) | Properties::All(names) = props {
            for key in names {
                if !values.iter().any(|(name, _)| key.dav() == Some(*name)) {
                    missing.push_str(&key.empty_xml());
                }
            }
        }
        let mut out = format!("<D:response><D:href>{}</D:href>", escape(&self.href));
        if !found.is_empty() || missing.is_empty() {
            append(&mut out, "200 OK", &found);
        }
        if !missing.is_empty() {
            append(&mut out, "404 Not Found", &missing);
        }
        out.push_str("</D:response>");
        out
    }
}

fn append(out: &mut String, status: &str, body: &str) {
    out.push_str(&format!(
        "<D:propstat><D:prop>{body}</D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat>"
    ));
}

pub(crate) fn render(resources: &[Resource], props: &Properties) -> Result<String, DavError> {
    let mut out =
        String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    for resource in resources {
        out.push_str(&resource.response(props));
        if out.len() > 32 * 1024 * 1024 {
            return Err(DavError::TooLarge);
        }
    }
    out.push_str("</D:multistatus>");
    Ok(out)
}

/// Percent-encode each segment of a virtual path into an RFC 3986 `<D:href>` value.
fn encode_href(segments: &[&str], is_collection: bool) -> String {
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
pub(crate) fn escape(raw: &str) -> String {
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
