# Multi-stage Dockerfile for 24/7 headless `localpeerd` creator seedbox & channel mirror.
# License: MIT OR Apache-2.0

FROM rust:1.93-slim-bookworm AS builder
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config ca-certificates && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps ./apps
RUN cargo build --release -p localpeerd

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 localpeer \
    && mkdir -p /data && chown localpeer:localpeer /data
COPY --from=builder /src/target/release/localpeerd /usr/local/bin/localpeerd
USER localpeer
VOLUME ["/data"]
ENV LOCALPEER_PIN_BUDGET_GB=50
ENTRYPOINT ["localpeerd", "--vault", "/data"]
CMD ["start", "--pin-budget-gb", "50"]
