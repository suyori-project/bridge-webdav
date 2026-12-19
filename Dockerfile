FROM rust:1-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin suyori-bridge-webdav

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/suyori-bridge-webdav /usr/local/bin/suyori-bridge-webdav
USER 65532:65532
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/suyori-bridge-webdav"]
