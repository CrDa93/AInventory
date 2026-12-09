# syntax=docker/dockerfile:1
FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY migrations migrations
COPY web web
COPY db db
# cache mounts keep the crate registry and build artifacts between builds
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/ainventory /ainventory

FROM debian:trixie-slim
COPY --from=build /ainventory /usr/local/bin/ainventory
USER 65534:65534
ENV WEB_ADDR=0.0.0.0:8080 MCP_ADDR=0.0.0.0:8070 CHAT_ADDR=0.0.0.0:8090
EXPOSE 8080 8070 8090
ENTRYPOINT ["ainventory"]
CMD ["web"]
