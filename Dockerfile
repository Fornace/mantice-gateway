FROM rust:1.97-slim-bookworm AS build

RUN apt-get update \
    && apt-get install -y --no-install-recommends libcurl4-openssl-dev libsqlite3-dev pkg-config \
    && rustup component add clippy \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY ui ./ui
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libsqlite3-0 tar gzip \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home gateway \
    && mkdir -p /data \
    && chown gateway:gateway /data

COPY --from=build /build/target/release/mantice /usr/local/bin/mantice
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh

ENV BIND_ADDR=0.0.0.0:8080 \
    WORKERS=64 \
    WORKER_QUEUE_CAPACITY=256 \
    ADMIN_USERNAME=admin \
    SESSION_TTL_SECONDS=43200 \
    DATABASE_PATH=/data/gateway.db \
    MANTICE_BATCH_FILES_DIR=/data/batch-files \
    MANTICE_ALLOW_FRESH_INSTALL=1
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl --fail --silent http://127.0.0.1:8080/healthz >/dev/null || exit 1
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
