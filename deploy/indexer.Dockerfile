FROM rust:1.99.0-bookworm AS build
WORKDIR /src
COPY apps/indexer apps/indexer
COPY packages/clients/rust packages/clients/rust
COPY demo/fixtures demo/fixtures
COPY demo/idl demo/idl
ENV SQLX_OFFLINE=true
RUN cargo build --manifest-path apps/indexer/Cargo.toml --locked --release

FROM debian:13-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 chainproof && useradd --uid 10001 --gid 10001 --no-create-home chainproof
COPY --from=build /src/apps/indexer/target/release/chainproof-indexer /usr/local/bin/chainproof-indexer
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/chainproof-indexer"]
