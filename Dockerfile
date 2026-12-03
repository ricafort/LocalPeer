# syntax=docker/dockerfile:1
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
# Why BuildKit cache mounts: keeps Cargo's registry and compiled dependency artifacts
# across releases per architecture (`amd64`/`arm64`) so heavy crates (`iroh`, `aws-lc-sys`,
# `rusqlite`, `tantivy`) don't recompile from scratch. Copy the built binary out of the
# mounted `/src/target` before the RUN layer finishes so the runtime stage can COPY it.
ARG TARGETARCH
RUN --mount=type=cache,id=cargo-registry-${TARGETARCH},target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git-${TARGETARCH},target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=cargo-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release -p localpeerd \
    && cp /src/target/release/localpeerd /usr/local/bin/localpeerd

FROM debian:bookworm-slim
# Why UID/GID 1000 + setpriv entrypoint:
# - Default `USER 1000:1000` runs non-root out of the box (matching Umbrel `user: "1000:1000"`).
# - On CasaOS/ZimaOS where bind-mounted `/DATA/AppData/.../vault` is auto-created as `root:root`
#   on first boot, starting the container with `user: "0:0"` lets the entrypoint `chown /data`
#   to `1000:1000` and immediately drop privileges via `setpriv` (built into `util-linux`)
#   so `localpeerd` itself NEVER runs as root.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 localpeer \
    && useradd -m -u 1000 -g 1000 localpeer \
    && mkdir -p /data && chown localpeer:localpeer /data
COPY --from=builder /usr/local/bin/localpeerd /usr/local/bin/localpeerd
RUN cat <<'EOF' > /usr/local/bin/docker-entrypoint.sh
#!/bin/sh
set -eu
if [ "$(id -u)" = "0" ]; then
  mkdir -p /data
  chown -R 1000:1000 /data
  exec setpriv --reuid=1000 --regid=1000 --init-groups /usr/local/bin/localpeerd --vault /data "$@"
fi
exec /usr/local/bin/localpeerd --vault /data "$@"
EOF
RUN chmod 0755 /usr/local/bin/docker-entrypoint.sh
USER 1000:1000
VOLUME ["/data"]
# Read-only public web watch portal & seedbox status/health page (`--public-web 0.0.0.0:4780`).
EXPOSE 4780
ENV LOCALPEER_PIN_BUDGET_GB=50
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["start", "--public-web", "0.0.0.0:4780"]
