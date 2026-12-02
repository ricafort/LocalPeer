# Multi-stage Dockerfile for 24/7 headless `localpeerd` creator seedbox, channel mirror,
# and optional read-only `--public-web` browser watch server (amd64 + arm64).
# License: MIT OR Apache-2.0

FROM rust:1-slim-bookworm AS builder
WORKDIR /src
# `cmake` + `build-essential` are required by `aws-lc-sys` on linux/arm64 and linux/amd64.
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config cmake build-essential ca-certificates \
    && rm -rf /var/lib/apt/lists/*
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
# Optional read-only public web watch port when started with `--public-web 0.0.0.0:8080`.
EXPOSE 8080
ENV LOCALPEER_PIN_BUDGET_GB=50
ENTRYPOINT ["localpeerd", "--vault", "/data"]
CMD ["start", "--pin-budget-gb", "50"]
