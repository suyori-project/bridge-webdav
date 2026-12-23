// TLS, protobuf, and /media/ relay fixture. Real Core interoperability runs in deploy.
import { readFileSync } from "node:fs";
import { createSecureServer } from "node:http2";

const server = createSecureServer({
  key: readFileSync("/fixture/server.key"),
  cert: readFileSync("/fixture/server.pem"),
  allowHTTP1: true,
});

const PROFILE = "01950000-0000-7000-8000-000000000001";
const MOVIE = "01950000-0000-7000-8000-000000000002";
const PAYLOAD = Buffer.from("0123456789abcdefSUYORI_CONTAINER_RELAY_PAYLOAD");
const revoked = new Set();

function varint(n) {
  let v = BigInt(n);
  const out = [];
  while (v >= 0x80n) {
    out.push(Number((v & 0x7fn) | 0x80n));
    v >>= 7n;
  }
  out.push(Number(v));
  return Buffer.from(out);
}
function tag(field, wire) {
  return varint((field << 3) | wire);
}
function str(field, val) {
  const b = Buffer.from(val);
  return Buffer.concat([tag(field, 2), varint(b.length), b]);
}
function msg(field, ...parts) {
  const b = Buffer.concat(parts);
  return Buffer.concat([tag(field, 2), varint(b.length), b]);
}
function uvar(field, n) {
  return Buffer.concat([tag(field, 0), varint(n)]);
}

function canonicalMovie() {
  const refBody = Buffer.concat([str(1, MOVIE), uvar(2, 3)]); // MEDIA_DOMAIN_MOVIE = 3
  const ref = msg(1, refBody);
  const meta = msg(2, uvar(1, 3), msg(5, str(1, "en"), str(2, "Relay Film")));
  const entry = msg(3, str(1, PROFILE), msg(2, refBody));
  return Buffer.concat([ref, meta, entry]);
}

function listLibraryResponse() {
  const entry = msg(
    1,
    str(1, PROFILE),
    msg(2, str(1, MOVIE), uvar(2, 3)),
  );
  const media = msg(3, canonicalMovie());
  return Buffer.concat([entry, media]);
}

function getMediaResponse() {
  const media = msg(1, canonicalMovie());
  const file = msg(
    1,
    str(1, "opt-1"),
    str(3, "mp4"),
    uvar(4, PAYLOAD.length),
  );
  const inventory = msg(4, file);
  return Buffer.concat([media, inventory]);
}

function resolvePlaybackResponse() {
  const stream = msg(
    1,
    str(1, "sess-1"),
    uvar(2, 2), // DELIVERY_MODE_DIRECT_STREAM = 2
    str(3, "https://127.0.0.1:9443/media/streams/ticket-sess-1"),
    str(5, "mp4"),
    uvar(11, PAYLOAD.length),
    uvar(12, 1), // supports_byte_range = true
  );
  return Buffer.concat([stream, str(10, "opt-1")]);
}

function stopPlaybackResponse() {
  revoked.add("sess-1");
  return uvar(1, 1); // released = true
}

function serveRelay(req, res) {
  const ticket = req.url.slice("/media/streams/".length);
  const sessionId = ticket.startsWith("ticket-") ? ticket.slice(7) : "";
  if (!sessionId) {
    res.writeHead(404);
    return res.end();
  }
  if (revoked.has(sessionId)) {
    res.writeHead(410);
    return res.end();
  }
  const range = req.headers.range;
  if (range && range.startsWith("bytes=")) {
    const [s, e] = range.slice(6).split("-");
    const start = Number.parseInt(s, 10);
    const end = e ? Math.min(Number.parseInt(e, 10), PAYLOAD.length - 1) : PAYLOAD.length - 1;
    if (Number.isNaN(start) || Number.isNaN(end) || start > end || start >= PAYLOAD.length) {
      res.writeHead(416, { "content-range": `bytes */${PAYLOAD.length}` });
      return res.end();
    }
    const slice = PAYLOAD.subarray(start, end + 1);
    res.writeHead(206, {
      "accept-ranges": "bytes",
      "content-type": "video/mp4",
      "content-range": `bytes ${start}-${end}/${PAYLOAD.length}`,
      "content-length": String(slice.length),
    });
    return res.end(req.method === "HEAD" ? undefined : slice);
  }
  res.writeHead(200, {
    "accept-ranges": "bytes",
    "content-type": "video/mp4",
    "content-length": String(PAYLOAD.length),
  });
  return res.end(req.method === "HEAD" ? undefined : PAYLOAD);
}

server.on("request", (req, res) => {
  req.resume();
  if ((req.method === "GET" || req.method === "HEAD") && req.url?.startsWith("/media/streams/")) {
    return serveRelay(req, res);
  }
  if (
    req.method === "POST" &&
    req.headers["content-type"] === "application/proto"
  ) {
    if (req.url === "/suyori.api.v1.AuthService/ListAuthProviders") {
      res.writeHead(200, { "content-type": "application/proto" });
      return res.end();
    }
    const authed =
      req.headers.authorization?.startsWith("Bearer ") &&
      req.headers.authorization.length > 20;
    if (authed) {
      if (req.url === "/suyori.api.v1.ProfileService/ListProfiles") {
        res.writeHead(200, { "content-type": "application/proto" });
        return res.end(msg(1, str(1, PROFILE), uvar(4, 1)));
      }
      if (req.url === "/suyori.api.v1.LibraryService/ListLibraryEntries") {
        res.writeHead(200, { "content-type": "application/proto" });
        return res.end(listLibraryResponse());
      }
      if (req.url === "/suyori.api.v1.MediaService/GetMedia") {
        res.writeHead(200, { "content-type": "application/proto" });
        return res.end(getMediaResponse());
      }
      if (req.url === "/suyori.api.v1.PlaybackService/ResolvePlayback") {
        res.writeHead(200, { "content-type": "application/proto" });
        return res.end(resolvePlaybackResponse());
      }
      if (req.url === "/suyori.api.v1.PlaybackService/StopPlaybackSession") {
        res.writeHead(200, { "content-type": "application/proto" });
        return res.end(stopPlaybackResponse());
      }
    }
  }
  res.writeHead(401, { "content-type": "application/json" });
  res.end('{"code":"unauthenticated","message":"access denied"}');
});

server.listen(9443, "127.0.0.1", () => console.log("TLS ready"));
process.on("SIGTERM", () => process.exit(0));
