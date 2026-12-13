# syntax=docker/dockerfile:1

FROM rust:1-trixie AS build
WORKDIR /src

# Build dependencies once with stub targets so source edits reuse this layer.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin tests \
    && echo 'fn main() {}' > src/main.rs \
    && echo 'fn main() {}' > src/bin/streameast-launcher.rs \
    && echo 'fn main() {}' > tests/upgrade.rs \
    && touch src/lib.rs \
    && cargo build --release --locked --bin streameast \
    && rm -rf src tests

COPY src ./src
COPY tests ./tests
RUN touch src/main.rs src/lib.rs \
    && cargo build --release --locked --bin streameast

FROM node:26-trixie-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates tini \
    && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/target/release/streameast /usr/local/bin/streameast

LABEL org.opencontainers.image.source="https://github.com/PSubutai/Sports-Streamer" \
      org.opencontainers.image.description="StreamEast Stremio add-on for self-hosting" \
      org.opencontainers.image.licenses="NOASSERTION"

ENV STREAMEAST_BIND=0.0.0.0 \
    STREAMEAST_PORT=7000 \
    STREAMEAST_CATALOG_REFRESH=60

USER node
WORKDIR /home/node
EXPOSE 7000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["node", "-e", "fetch('http://127.0.0.1:'+(process.env.STREAMEAST_PORT||7000)+'/manifest.json').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"]

# tini forwards stop signals, so the add-on exits at once on docker stop.
ENTRYPOINT ["tini", "--", "streameast"]
