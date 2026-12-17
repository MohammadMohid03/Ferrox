# Builds ferrox-indexer and ferrox-api. Queries are checked against the
# committed `.sqlx` cache, so no database is needed at build time.
#
#   docker build -f docker/services.Dockerfile --target indexer -t ferrox-indexer .
#   docker build -f docker/services.Dockerfile --target api     -t ferrox-api .

FROM rust:1.100.1-bookworm AS build
WORKDIR /src
# RUSTUP_TOOLCHAIN overrides rust-toolchain.toml: the image already has
# 1.100.1, and the file's rustfmt/clippy components (lint only) would
# otherwise be downloaded on every build.
ENV SQLX_OFFLINE=true CARGO_TARGET_DIR=/target RUSTUP_TOOLCHAIN=1.100.1
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/target \
    cargo build --release --locked -p ferrox-indexer -p ferrox-api \
 && mkdir -p /out && cp /target/release/ferrox-indexer /target/release/ferrox-api /out/

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 ferrox
USER ferrox

FROM runtime AS indexer
COPY --from=build /out/ferrox-indexer /usr/local/bin/ferrox-indexer
EXPOSE 9100
ENTRYPOINT ["ferrox-indexer"]

FROM runtime AS api
COPY --from=build /out/ferrox-api /usr/local/bin/ferrox-api
EXPOSE 8080
ENTRYPOINT ["ferrox-api"]
