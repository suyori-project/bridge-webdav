// TLS and protobuf transport fixture. Real Core interoperability runs in deploy.
import { readFileSync } from "node:fs";
import { createSecureServer } from "node:http2";

const server = createSecureServer({
  key: readFileSync("/fixture/server.key"),
  cert: readFileSync("/fixture/server.pem"),
  allowHTTP1: true,
});
const profile = Buffer.from("01950000-0000-7000-8000-000000000001");
server.on("request", (req, res) => {
  req.resume();
  if (
    req.method === "POST" &&
    req.headers["content-type"] === "application/proto"
  ) {
    if (req.url === "/suyori.api.v1.AuthService/ListAuthProviders") {
      res.writeHead(200, { "content-type": "application/proto" });
      return res.end();
    }
    if (
      req.url === "/suyori.api.v1.ProfileService/ListProfiles" &&
      req.headers.authorization?.startsWith("Bearer ") &&
      req.headers.authorization.length > 20
    ) {
      // ListProfilesResponse with profile_id and is_default.
      res.writeHead(200, { "content-type": "application/proto" });
      return res.end(
        Buffer.concat([
          Buffer.from([10, 40, 10, 36]),
          profile,
          Buffer.from([32, 1]),
        ]),
      );
    }
  }
  res.writeHead(401, { "content-type": "application/json" });
  res.end('{"code":"unauthenticated","message":"access denied"}');
});
server.listen(9443, "127.0.0.1", () => console.log("TLS ready"));

process.on("SIGTERM", () => process.exit(0));
