# Repository Instructions (`bridge-webdav`)

## Scope
Optional public stateless read-only RFC 4918 WebDAV bridge for Suyori (`AGPL-3.0-or-later`).

## Architectural Rules
- Strict ADR-0009 boundary: consume **only** `suyori-contracts` Public ConnectRPC API (`suyori.api.v1.*`). Never add PostgreSQL (`sqlx`, `postgres`) dependencies or access core state directly.
- Never proxy media stream bytes: `HEAD` and `GET` on media files must issue HTTP `307 Temporary Redirect` directly to the stream URL resolved by `PlaybackService.ResolvePlayback`.
- Implement RFC 4918 `OPTIONS`, `PROPFIND` (Depth `0` and `1`; reject `infinity` with `403`), `HEAD`, and `GET` cleanly; reject write methods with `405 Method Not Allowed`.
- Keep `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]` on `src/lib.rs`, with zero `.unwrap()` or `.expect()` in production paths.
- Load optional service API tokens strictly from `file://` paths via `suyori_plugin_sdk::read_secret_file` and `SecretString`; never log secret values.

## Validation
Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `cargo-deny check`. Sign commits with `git commit -S`.
