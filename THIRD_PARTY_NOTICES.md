# Third-Party Notices

`suyori-project/bridge-webdav` is licensed under `AGPL-3.0-or-later`.

Key direct dependencies (audited via `deny.toml` and `cargo-deny` in CI):
- `suyori-contracts`, `suyori-plugin-sdk` (`MIT OR Apache-2.0`) — Suyori ConnectRPC v1 public API client contracts and TLS configuration
- `axum`, `tokio`, `tracing`, `tracing-subscriber` (`MIT`) — Async HTTP server runtime and structured logging
- `http`, `percent-encoding`, `thiserror`, `url` (`MIT OR Apache-2.0`) — HTTP types, RFC 3986 path encoding, typed errors, and URL validation
- `base64` (`MIT OR Apache-2.0`) and `uuid` (`Apache-2.0 OR MIT`) handle Basic credentials and canonical identifiers.
- `roxmltree` (`MIT OR Apache-2.0`) and `httpdate` (`MIT OR Apache-2.0`) parse property requests and format modification dates.
- `reqwest` (`MIT OR Apache-2.0`) drives HTTP integration tests.

The SDK's TLS dependencies include `rustls-webpki` and `untrusted` (ISC), `ring` (Apache-2.0 AND ISC), `aws-lc-rs` and `aws-lc-sys` (ISC and the bundled Apache, MIT and BSD license terms), and the `webpki-roots` certificate data (CDLA-Permissive-2.0). See the pinned crates for their full notices.
