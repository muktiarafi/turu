# syntax=docker/dockerfile:1
#
# Turu without a window (docs/HEADLESS.md, "Docker"): builds the app from this checkout and runs
# it with `--headless`; `turu-mcp` (docs/MCP.md) comes with it. Check out the submodules first (`git submodule update --init ruffle`).
#
#   docker build -t turu .
#   docker compose up -d          # compose.yaml, with docker/turu.env
#
# Build arguments: PROFILE (`dist`, as the release packages; `release` builds faster) and
# TURU_VERSION (the version Turu reports and compares with its releases; default the crate's).
#
# Targets:
#   default (ruffle):   docker build -t turu .
#   slim (protocol):    docker build --target protocol -t turu-headless .

ARG DEBIAN=bookworm

# ---------------------------------------------------------------------------
# Slim Flashless target (`--target protocol`): builds `turu-headless` + `turu-mcp`
# without Ruffle, Java, libclang, audio, fontconfig, or freetype.
# ---------------------------------------------------------------------------
FROM rust:1-${DEBIAN} AS build-protocol

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .

ARG PROFILE=dist
ARG TURU_VERSION=
ENV CFG_RELEASE_CHANNEL=stable

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    if [ -n "$TURU_VERSION" ]; then export TURU_VERSION; else unset TURU_VERSION; fi \
    && cargo build --locked --package turu_protocol --bin turu-headless --profile "$PROFILE" \
    && cargo build --locked --package turu_mcp --profile "$PROFILE" \
    && install -D -m 755 "target/$PROFILE/turu-headless" /out/turu-headless \
    && install -D -m 755 "target/$PROFILE/turu-mcp" /out/turu-mcp \
    && strip --strip-debug /out/turu-headless /out/turu-mcp

FROM debian:${DEBIAN}-slim AS protocol

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libssl3 ca-certificates tini \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --create-home --home-dir /home/turu turu \
    && install -d -o turu -g turu /opt/turu /data
COPY --from=build-protocol --chown=turu:turu /out/turu-headless /out/turu-mcp /opt/turu/
# Expose `turu-headless` at `/opt/turu/turu` as well so `turu-entrypoint` and `compose.yaml`
# work identically to the Ruffle image.
RUN ln -s /opt/turu/turu-headless /opt/turu/turu \
    && ln -s /opt/turu/turu-mcp /usr/local/bin/turu-mcp
COPY --chmod=755 docker/entrypoint.sh /usr/local/bin/turu-entrypoint
COPY README.md LICENSE /opt/turu/

USER turu
ENV TURU_DATA_DIR=/data \
    TURU_API=0.0.0.0:9091 \
    TURU_BACKEND=protocol
VOLUME /data
EXPOSE 9091 9021
WORKDIR /data

ENTRYPOINT ["tini", "--", "turu-entrypoint"]

# ---------------------------------------------------------------------------
# Default Ruffle target: full headless `turu` with Ruffle null renderer.
# ---------------------------------------------------------------------------
FROM rust:1-${DEBIAN} AS build

# .github/linux-dependencies.txt, Java for Ruffle's playerglobal (asc.jar) and libclang for
# jpegxr's bindgen (GitHub's runners have the last two already).
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libasound2-dev libudev-dev libfontconfig-dev libfreetype6-dev libssl-dev \
        openjdk-17-jre-headless libclang-dev cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .

ARG PROFILE=dist
ARG FEATURES=software_video,external_video,lzma,jpegxr,fontconfig-dlopen
ARG TURU_VERSION=
ENV CFG_RELEASE_CHANNEL=stable

# The registry and target folder are build caches, kept between builds; the binary is copied out
# of them in the same step.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    if [ -n "$TURU_VERSION" ]; then export TURU_VERSION; else unset TURU_VERSION; fi \
    && cargo build --locked --package turu --profile "$PROFILE" \
        --no-default-features --features "$FEATURES" \
    && cargo build --locked --package turu_mcp --profile "$PROFILE" \
    && install -D -m 755 "target/$PROFILE/turu" /out/turu \
    && install -D -m 755 "target/$PROFILE/turu-mcp" /out/turu-mcp \
    && strip --strip-debug /out/turu /out/turu-mcp

FROM debian:${DEBIAN}-slim

# docs/HEADLESS.md's runtime libraries, CA certificates for HTTPS, tini to pass signals on.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libasound2 libudev1 libssl3 libfontconfig1 libfreetype6 ca-certificates tini \
    && rm -rf /var/lib/apt/lists/*

# The program's folder belongs to the user that runs it, so `POST /update` can replace the binary
# (it lasts until the container is recreated: rebuild the image to keep an update).
RUN useradd --system --create-home --home-dir /home/turu turu \
    && install -d -o turu -g turu /opt/turu /data
COPY --from=build --chown=turu:turu /out/turu /out/turu-mcp /opt/turu/
# The MCP server (docs/MCP.md), for `docker exec -i <container> turu-mcp`.
RUN ln -s /opt/turu/turu-mcp /usr/local/bin/turu-mcp
COPY --chmod=755 docker/entrypoint.sh /usr/local/bin/turu-entrypoint
COPY README.md LICENSE LICENSE-RUFFLE.md /opt/turu/

USER turu
ENV TURU_DATA_DIR=/data \
    TURU_API=0.0.0.0:9091
VOLUME /data
EXPOSE 9091 9021
WORKDIR /data

ENTRYPOINT ["tini", "--", "turu-entrypoint"]
