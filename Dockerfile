# Build and run austeris in a container.
#
# One image holds every service. With no argument it runs all of them in one
# process (ADR 0008); `serve <service>` runs one, for an installation with a
# container per service (ADR 0005). The published image is built for amd64 and
# arm64 - the stand is a Raspberry Pi.

# The web interface first: it is compiled into the binary (ADR 0011), so the
# Rust build needs `web/dist` to hold the real thing. Built on the build
# platform - the bundle is the same bytes on every architecture, and Node under
# emulation would only make it slower.
FROM --platform=$BUILDPLATFORM node:22-slim AS web
WORKDIR /web
RUN corepack enable
# Manifest and lockfile alone, so a source edit does not re-resolve the tree.
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1-slim-trixie AS chef
WORKDIR /src
# protoc compiles the service contracts (ADR 0003). The generated Rust is built
# here rather than committed, so a stale checked-in copy cannot disagree with
# the .proto files it came from.
RUN apt-get update \
    && apt-get install --no-install-recommends -y protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --locked

# The dependency graph, read from the whole workspace rather than listed here:
# a hand-written list of crates is one a new crate silently falls out of, and
# only `docker build` notices - never the gate.
FROM chef AS plan
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
# Dependencies first, from the recipe alone, so editing source does not rebuild
# the whole tree. The proto crate's build script runs even here, so the
# contracts come across with it.
COPY --from=plan /src/recipe.json recipe.json
COPY proto ./proto
RUN cargo chef cook --release --recipe-path recipe.json
COPY . .
COPY --from=web /web/dist ./web/dist
RUN cargo build --release --bin austeris

FROM debian:trixie-slim
# ca-certificates for TLS to PostgreSQL and to price sources; curl so the
# healthcheck below needs no layer of its own. Tesseract, with English and
# Spanish, reads an exchange office's slip from a photo on this machine - no
# picture of anyone's money is sent away to be read (ADR 0014).
RUN apt-get update \
    && apt-get install --no-install-recommends -y ca-certificates curl tesseract-ocr tesseract-ocr-eng tesseract-ocr-spa \
    && rm -rf /var/lib/apt/lists/*

# An unprivileged user: no service needs anything root grants. The folder
# receipts are dropped in is theirs to move files out of, and the one copies of
# the books are kept in is theirs alone - a volume mounted there takes its
# owner and its mode from it.
RUN useradd --system --create-home --uid 10001 austeris \
    && mkdir /inbox /backups && chown austeris /inbox /backups && chmod 700 /backups
USER austeris

COPY --from=build /src/target/release/austeris /usr/local/bin/austeris

EXPOSE 8080
# Readiness, not liveness: a process running every service binds this port only
# after each schema is migrated to the version this build expects, and a
# service on its own answers /readyz by checking its schema. Either way a
# container reporting healthy can actually serve.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/readyz || exit 1

ENTRYPOINT ["austeris"]
CMD ["serve"]
