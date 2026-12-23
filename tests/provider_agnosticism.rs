//! Static guard enforcing that production code remains strictly
//! provider-agnostic (zero hardcoded provider brands, plugin IDs, or routes).

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_TOKENS: &[&str] = &[
    "anilist",
    "myanimelist",
    "simkl",
    "trakt",
    "tmdb",
    "themoviedb",
    "tvdb",
    "thetvdb",
    "anidb",
    "newznab",
    "torznab",
    "prowlarr",
    "opensubtitles",
    "aniskip",
    "discord",
    "kitsu",
    "imdb",
    "fanart",
    "jellyfin",
    "plex",
];

const PLUGIN_PREFIXES: &[&str] = &[
    "library_",
    "metadata_",
    "catalog_",
    "recommendation_",
    "source_",
    "indexer_",
    "intel_",
    "enrichment_",
    "subtitles_",
    "presence_",
    "notify_",
    "identity_",
    "mapping_",
    "storage_",
];

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("read directory");
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
            && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
        {
            out.push(path);
        }
    }
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn find_word_token(lower: &str, token: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(offset) = lower[start..].find(token) {
        let pos = start + offset;
        let end = pos + token.len();
        let before_ok = pos == 0 || !is_word_byte(bytes[pos - 1]);
        let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn find_plugin_id(lower: &str) -> Option<&'static str> {
    let bytes = lower.as_bytes();
    for prefix in PLUGIN_PREFIXES {
        let mut start = 0;
        while let Some(offset) = lower[start..].find(prefix) {
            let pos = start + offset;
            let end = pos + prefix.len();
            let before_ok = pos == 0 || !is_word_byte(bytes[pos - 1]);
            let after_ok = end < bytes.len() && bytes[end].is_ascii_lowercase();
            if before_ok && after_ok {
                return Some(*prefix);
            }
            start = pos + 1;
        }
    }
    None
}

fn scan_content(path: &Path, content: &str, findings: &mut Vec<String>) {
    for (idx, line) in content.lines().enumerate() {
        if line.trim() == "#[cfg(test)]" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        for token in FORBIDDEN_TOKENS {
            if find_word_token(&lower, token) {
                findings.push(format!(
                    "{}:{}: forbidden provider token `{token}`",
                    path.display(),
                    idx + 1
                ));
            }
        }
        if lower.contains("/plugins/") {
            findings.push(format!(
                "{}:{}: hardcoded `/plugins/` route",
                path.display(),
                idx + 1
            ));
        }
        if let Some(prefix) = find_plugin_id(&lower)
            && !lower.contains("source_plugin_id")
            && !lower.contains("source_id")
        {
            findings.push(format!(
                "{}:{}: hardcoded plugin identifier prefix `{prefix}`",
                path.display(),
                idx + 1
            ));
        }
    }
}

#[test]
fn production_code_is_provider_agnostic() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_rs(&manifest_dir.join("src"), &mut files);
    assert!(!files.is_empty(), "expected production files to scan");

    let mut findings = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read source file");
        let rel = path.strip_prefix(&manifest_dir).unwrap_or(&path);
        scan_content(rel, &content, &mut findings);
    }
    assert!(
        findings.is_empty(),
        "provider-agnosticism violations detected:\n{}",
        findings.join("\n")
    );
}
