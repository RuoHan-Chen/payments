FROM rust:1.95.0-bookworm AS rust-build
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
RUN cargo build --locked --release -p payments-gateway --bins

FROM node:22-bookworm-slim AS hcs-build
WORKDIR /app/scripts
COPY scripts/package.json scripts/package-lock.json ./
RUN npm ci --omit=dev

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-build /build/target/release/payments-gateway /build/target/release/payments-validator /usr/local/bin/
COPY --from=hcs-build /usr/local/bin/node /usr/local/bin/node
COPY --from=hcs-build /app/scripts/node_modules /app/scripts/node_modules
COPY scripts/hcs-submit.mjs scripts/railway-start.sh /app/scripts/
EXPOSE 3000
ENTRYPOINT ["/bin/bash", "/app/scripts/railway-start.sh"]
