//! Bounded, namespace-aware RFC 4918 PROPFIND selection.
use crate::handlers::DavError;
use crate::xml::escape;
use roxmltree::{Document, Node, ParsingOptions};

#[derive(PartialEq, Eq)]
pub(crate) struct Name {
    namespace: String,
    local: String,
}

impl Name {
    pub(crate) fn dav(&self) -> Option<&str> {
        (self.namespace == "DAV:").then_some(&self.local)
    }

    pub(crate) fn empty_xml(&self) -> String {
        // The local part comes only from an XML-validated element name.
        let local = &self.local;
        match &*self.namespace {
            "DAV:" => format!("<D:{local}/>"),
            "" => format!("<{local}/>"),
            _ => format!("<P:{local} xmlns:P=\"{}\"/>", escape(&self.namespace)),
        }
    }
}

pub(crate) enum Properties {
    All(Vec<Name>),
    Names,
    Selected(Vec<Name>),
}

fn names(node: Node<'_, '_>) -> Result<Vec<Name>, DavError> {
    let mut list = Vec::new();
    for e in node.children().filter(Node::is_element) {
        let q = e.tag_name();
        let prop = Name {
            namespace: q.namespace().unwrap_or_default().into(),
            local: q.name().into(),
        };
        if e.children().any(|n| n.is_element())
            || prop.local.len() > 128
            || prop.namespace.len() > 512
            || list.len() >= 64
            || matches!(
                prop.namespace.as_str(),
                roxmltree::NS_XML_URI | roxmltree::NS_XMLNS_URI
            )
        {
            return Err(DavError::Invalid);
        }
        if !list.contains(&prop) {
            list.push(prop);
        }
    }
    Ok(list)
}

impl Properties {
    pub(crate) fn parse(raw: &[u8]) -> Result<Self, DavError> {
        let text = std::str::from_utf8(raw)
            .map_err(|_| DavError::Invalid)?
            .trim();
        if text.is_empty() {
            return Ok(Self::All(Vec::new()));
        }
        let xml = Document::parse_with_options(
            text,
            ParsingOptions {
                allow_dtd: false,
                nodes_limit: 256,
                ..Default::default()
            },
        )
        .map_err(|_| DavError::Invalid)?;
        let root = xml.root_element();
        if !root.has_tag_name(("DAV:", "propfind"))
            || root
                .descendants()
                .any(|n| n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err(DavError::Invalid);
        }
        let children: Vec<_> = root.children().filter(Node::is_element).collect();
        let is = |node: &Node<'_, '_>, name| node.has_tag_name(("DAV:", name));
        let empty = |node: &Node<'_, '_>| !node.children().any(|n| n.is_element());
        match children.as_slice() {
            [all] if is(all, "allprop") && empty(all) => Ok(Self::All(Vec::new())),
            [all, include] if is(all, "allprop") && empty(all) && is(include, "include") => {
                Ok(Self::All(names(*include)?))
            }
            [prop] if is(prop, "prop") => Ok(Self::Selected(names(*prop)?)),
            [prop] if is(prop, "propname") && empty(prop) => Ok(Self::Names),
            _ => Err(DavError::Invalid),
        }
    }
}
