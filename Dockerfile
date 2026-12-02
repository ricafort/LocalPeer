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
# Why UID/GID 1000: matches Umbrel (`user: "1000:1000"`), CasaOS/ZimaOS, and standard Linux hosts
# so bind-mounted `/data` vault directories are writable on first boot without running as root.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 localpeer \
    && useradd -m -u 1000 -g 1000 localpeer \
    && mkdir -p /data && chown localpeer:localpeer /data
COPY --from=builder /src/target/release/localpeerd /usr/local/bin/localpeerd
USER 1000:1000
VOLUME ["/data"]
# Read-only public web watch portal & seedbox status/health page (`--public-web 0.0.0.0:4780`).
EXPOSE 4780
ENV LOCALPEER_PIN_BUDGET_GB=50
ENTRYPOINT ["localpeerd", "--vault", "/data"]
CMD ["start", "--public-web", "0.0.0.0:4780"]
