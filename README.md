# Suyori WebDAV bridge

Browse an owned Suyori library from a read-only WebDAV client. The bridge is a stateless consumer of the [Suyori Public API](https://github.com/suyori-project/contracts). It does not access the database or relay video bytes.

This is pre-release software. The repository tests use an isolated ConnectRPC peer. Track real Core and player integration in [issue #1](https://github.com/suyori-project/bridge-webdav/issues/1) and the [deployment suite](https://github.com/suyori-project/deploy/issues/10).

## Connecting

Serve the bridge behind HTTPS. The listener speaks HTTP. Keep it private to the TLS terminator and disable request credential and redirect logging.

Choose Basic authentication in your player. Enter an owned profile UUID as the username, or enter `default` to use your own default profile. The password is a current Suyori access token. When it expires, use a new session. Never enter an identity provider password. The bridge asks Core to authenticate every library request. It rejects the former shared-token and fallback-profile settings.

The library has three top-level collections, `Anime`, `Shows` and `Movies`. Each title has a directory. A show with two seasons can have files such as `S02E01 - Arrival [episode UUID].mp4`. Anime retains entry-based numbering. Files use the highest-ranked eligible option per episode or standalone title. Only files for which Core can determine the size and container without starting playback appear. A title with no eligible files has an empty directory.

## Operating the bridge

| Variable | Default | Meaning |
| --- | --- | --- |
| `SUYORI_LISTEN_ADDR` | `127.0.0.1:8081` on the host, `0.0.0.0:8081` in the image | HTTP listener |
| `SUYORI_CORE_API_URL` | `http://127.0.0.1:8080` | Public API origin. Non-loopback destinations require HTTPS. |
| `SUYORI_CORE_CA_FILE` | Public trust roots | Optional absolute `file://` URI for a PEM CA bundle that replaces the public roots. |
| `SUYORI_CORE_TIMEOUT_SECS` | `15` | Per-RPC timeout, from 1 to 300 seconds. |

Use a Core build supporting library media projections and read-only file inventories. The bridge rejects incomplete responses. A single listing has a limit of 50,000 titles and 32 MiB of XML. Oversized results return 507 without silently truncating a page.

- `OPTIONS` advertises available methods. `/healthz` checks the connection to Core using provider discovery.
- `PROPFIND` supports depths 0 and 1. Specify the depth explicitly. Infinite depth returns 403. File properties include byte length, content type and the observed modification time when available.
- File `GET` and `HEAD` request a header-free URL for the exact option and return 307. The player must follow redirects without forwarding credentials to other origins. If Core still requires custom headers or the file has changed, the bridge rejects the stream and asks Core to release the session.
- Write methods return 405.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
docker build -t local/webdav:verify .
python3 scripts/check_container.py local/webdav:verify
```

The image check needs Python 3, OpenSSL and Docker. For Podman, pass `podman` as the last argument. The suite generates a temporary test CA, checks that unknown certificates fail, then exercises Basic authentication and directory listing across a bridge restart.

Licensed under [AGPL-3.0-or-later](LICENSE).
