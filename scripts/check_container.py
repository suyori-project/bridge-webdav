#!/usr/bin/env python3
"""Exercise the non-root bridge image using an isolated HTTPS Connect peer."""

import base64
import http.client
import secrets
import subprocess
import sys
import tempfile
import time
from pathlib import Path

RUNTIME = sys.argv[2] if len(sys.argv) > 2 else "docker"
IMAGE = sys.argv[1]
PEER = Path(__file__).resolve().parents[1] / "tests" / "core-peer.mjs"


def runtime(*args):
    return subprocess.check_output([RUNTIME, *args], text=True).strip()


def generate(folder):
    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, cwd=folder, capture_output=True)

    openssl(
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:P-256",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=Ephemeral test CA",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    openssl(
        "req",
        "-new",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:P-256",
        "-nodes",
        "-subj",
        "/CN=core",
        "-keyout",
        "server.key",
        "-out",
        "server.csr",
    )
    (folder / "ext").write_text(
        "basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n"
    )
    openssl(
        "x509",
        "-req",
        "-in",
        "server.csr",
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-out",
        "server.pem",
        "-days",
        "1",
        "-extfile",
        "ext",
    )


def request(port, method, path, headers=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        conn.request(method, path, headers=headers or {})
        reply = conn.getresponse()
        return reply.status, reply.headers, reply.read()
    finally:
        conn.close()


def wait(port, expected):
    for _ in range(80):
        try:
            if request(port, "GET", "/healthz")[0] == expected:
                return
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(0.2)
    raise AssertionError(f"health did not return {expected}")


def verify(port):
    wait(port, 200)
    code, headers, _ = request(port, "PROPFIND", "/", {"Depth": "1"})
    assert code == 401 and headers["WWW-Authenticate"].startswith("Basic ")
    credential = base64.b64encode(
        ("default:" + secrets.token_hex(16)).encode()
    ).decode()
    auth = {"Authorization": "Basic " + credential}
    code, headers, xml = request(
        port, "PROPFIND", "/", {"Depth": "1", **auth}
    )
    assert code == 207 and headers["Cache-Control"] == "private, no-store"
    assert all(f"/{name}/".encode() in xml for name in ("Anime", "Shows", "Movies"))
    assert request(port, "DELETE", "/Movies/")[0] == 405
    # Verify authorized /media/ relay redirect for a real file path.
    movie_dir = "/Movies/Relay%20Film%20%5B01950000-0000-7000-8000-000000000002%5D/"
    code, _, listing = request(port, "PROPFIND", movie_dir, {"Depth": "1", **auth})
    assert code == 207 and b".mp4" in listing
    movie_file = (
        f"{movie_dir}Relay%20Film%20%5B01950000-0000-7000-8000-000000000002%5D.mp4"
    )
    code, headers, body = request(port, "GET", movie_file, auth)
    assert code == 307 and not body
    location = headers["Location"]
    assert location == "https://127.0.0.1:9443/media/streams/ticket-sess-1"
    return location


def verify_relay_range_and_revocation(peer, folder, location):
    check_js = f"""
import {{ readFileSync }} from "node:fs";
import {{ request }} from "node:https";
const ca = readFileSync("/ca.pem");
function call(method, path, headers = {{}}) {{
  return new Promise((resolve, reject) => {{
    const req = request("https://127.0.0.1:9443" + path, {{ method, ca, headers }}, (res) => {{
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({{ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }}));
    }});
    req.on("error", reject);
    req.end();
  }});
}}
const path = new URL({location!r}).pathname;
const ranged = await call("GET", path, {{ Range: "bytes=0-15" }});
if (ranged.status !== 206 || ranged.body.toString() !== "0123456789abcdef") {{
  throw new Error("unexpected range response: " + ranged.status + " " + ranged.body.toString());
}}
const stopped = await call("POST", "/suyori.api.v1.PlaybackService/StopPlaybackSession", {{
  "content-type": "application/proto",
  "authorization": "Bearer " + "x".repeat(32),
}});
if (stopped.status !== 200) throw new Error("stop failed: " + stopped.status);
const revoked = await call("GET", path);
if (revoked.status !== 410) throw new Error("expected 410 after revoke, got " + revoked.status);
"""
    subprocess.run(
        [
            RUNTIME,
            "run",
            "--rm",
            "--network",
            f"container:{peer}",
            "-v",
            f"{folder}/ca.pem:/ca.pem:ro",
            "docker.io/library/node:22-alpine",
            "node",
            "--input-type=module",
            "-e",
            check_js,
        ],
        check=True,
    )


def exercise(folder):
    generate(folder)
    # A rootless namespace and a Docker daemon can see different owners for
    # the same 0600 bind mount. Keep the key private and run as its owner.
    owner = runtime(
        "run",
        "--rm",
        "--network",
        "none",
        "--cap-drop=all",
        "-v",
        f"{folder}/server.key:/server.key:ro",
        "docker.io/library/node:22-alpine",
        "stat",
        "-c",
        "%u:%g",
        "/server.key",
    )
    peer = runtime(
        "run",
        "--user",
        owner,
        "-d",
        "--read-only",
        "--cap-drop=all",
        "-p",
        "127.0.0.1::8081",
        "-v",
        f"{PEER}:/fixture/peer.mjs:ro",
        "-v",
        f"{folder}/server.key:/fixture/server.key:ro",
        "-v",
        f"{folder}/server.pem:/fixture/server.pem:ro",
        "docker.io/library/node:22-alpine",
        "node",
        "/fixture/peer.mjs",
    )
    try:
        for _ in range(60):
            if "TLS ready" in runtime("logs", peer).splitlines():
                break
            if runtime("inspect", "--format", "{{.State.Running}}", peer) != "true":
                raise AssertionError("TLS peer exited before startup")
            time.sleep(0.1)
        else:
            raise AssertionError("TLS peer did not become ready")
        port = int(runtime("port", peer, "8081/tcp").splitlines()[0].split(":")[-1])
        for trusted in (False, True):
            args = (
                [
                    "-v",
                    f"{folder}/ca.pem:/ca.pem:ro",
                    "-e",
                    "SUYORI_CORE_CA_FILE=file:///ca.pem",
                ]
                if trusted
                else []
            )
            app = runtime(
                "run",
                "-d",
                "--read-only",
                "--cap-drop=all",
                "--network",
                f"container:{peer}",
                "-e",
                "SUYORI_CORE_API_URL=https://127.0.0.1:9443",
                *args,
                IMAGE,
            )
            try:
                assert (
                    runtime("inspect", "--format", "{{.Config.User}}", app).split(":")[
                        0
                    ]
                    == "65532"
                )
                if not trusted:
                    wait(port, 503)
                    print("Untrusted upstream certificate rejected")
                else:
                    location = verify(port)
                    runtime("restart", app)
                    location = verify(port)
                    verify_relay_range_and_revocation(peer, folder, location)
                    print(
                        "Trusted TLS, Basic auth, PROPFIND, /media/ redirect, range, revocation and restart passed"
                    )
                runtime("stop", app)
                assert runtime("inspect", "--format", "{{.State.ExitCode}}", app) == "0"
            finally:
                runtime("rm", "-f", app)
    finally:
        runtime("rm", "-f", peer)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
