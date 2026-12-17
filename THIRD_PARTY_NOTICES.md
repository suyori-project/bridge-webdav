# Third-Party Notices

`suyori-project/bridge-webdav` is licensed under `AGPL-3.0-or-later`.

Key direct dependencies (audited via `deny.toml` and `cargo-deny` in CI):
- `suyori-contracts`, `suyori-plugin-sdk` (`MIT OR Apache-2.0`) — Suyori ConnectRPC v1 public API client contracts and `file://` secret loader
- `axum`, `tokio`, `tracing`, `tracing-subscriber` (`MIT`) — Async HTTP server runtime and structured logging
- `http`, `percent-encoding`, `thiserror`, `url` (`MIT OR Apache-2.0`) — HTTP types, RFC 3986 path encoding, typed errors, and URL validation
