# Suyori WebDAV Compatibility Bridge

> **Status:** Pre-alpha compatibility shim — paused pending Milestone 1. Tested only against mocked backends; missing HTTP Basic Auth, `getcontentlength`/`getlastmodified`, real container extensions, UUID profile defaults, upstream header handling on 307 redirects, and TLS to `core`. See [issue #1](https://github.com/suyori-project/bridge-webdav/issues/1) and the [Suyori Roadmap](https://github.com/orgs/suyori-project/projects/1).

Optional stateless read-only RFC 4918 WebDAV bridge for [Suyori](https://github.com/suyori-project), licensed under `AGPL-3.0-or-later`.

`suyori-bridge-webdav` exposes Suyori's `Anime`, `Shows`, and `Movies` libraries as a virtual read-only WebDAV hierarchy for external players (such as Infuse, Kodi, or VLC) without adding legacy protocol support to `suyori-core`.

## Architecture

- **Stateless Public API consumer:** Communicates exclusively with `suyori-core` over `suyori.api.v1.MediaService` and `suyori.api.v1.PlaybackService` ConnectRPC endpoints. Zero PostgreSQL dependencies or local state.
- **Direct-play HTTP 307 redirects:** `HEAD` and `GET` on virtual media files call `PlaybackService.ResolvePlayback` and issue HTTP `307 Temporary Redirect` directly to the resolved stream URL with zero media byte proxying.

## Virtual Hierarchy & Methods

```text
/
├── Anime/
│   └── <Title> [<canonical_media_id>]/
│       └── Episode 01 - <Episode Title> [<canonical_episode_id>].mkv
├── Shows/
│   └── <Title> [<canonical_media_id>]/
│       └── S01E01 - <Episode Title> [<canonical_episode_id>].mkv
└── Movies/
    └── <Title> [<canonical_media_id>]/
        └── <Title> [<canonical_media_id>].mkv
```

- `OPTIONS` — Returns `DAV: 1` and `Allow: OPTIONS, PROPFIND, HEAD, GET`
- `PROPFIND` (`Depth: 0` or `Depth: 1`) — Returns RFC 4918 `207 Multi-Status` XML (`xmlns:D="DAV:"`)
- `HEAD` / `GET` (on media files) — Returns HTTP `307 Temporary Redirect` with `Location` pointing to the direct stream URL
- Mutating methods (`PUT`, `DELETE`, `MKCOL`, `MOVE`, `COPY`, `PROPPATCH`) — Rejected with `405 Method Not Allowed`

## Configuration

| Environment Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `SUYORI_LISTEN_ADDR` | No | `0.0.0.0:8081` | HTTP listen address for WebDAV clients |
| `SUYORI_CORE_API_URL` | No | `http://127.0.0.1:8080` | Suyori core ConnectRPC Public API base URL |
| `SUYORI_API_TOKEN_FILE` | No | — | Optional `file://` path to a default bearer token for `suyori-core` |
| `SUYORI_DEFAULT_PROFILE_ID` | No | `default` | Profile ID used for library/playback ConnectRPC queries |
| `SUYORI_CORE_TIMEOUT_SECS` | No | `15` | Per-RPC timeout in seconds when calling `suyori-core` |

## Related Documentation

- Architecture and stateless bridges: [`suyori-project/docs`](https://github.com/suyori-project/docs)
- Public API wire contracts (`public.proto`): [`suyori-project/contracts`](https://github.com/suyori-project/contracts)
- Contribution guidelines: [`CONTRIBUTING.md`](https://github.com/suyori-project/.github/blob/main/CONTRIBUTING.md)

## Building and Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```
