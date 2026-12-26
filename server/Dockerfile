# Comanche Gold dedicated server + web mission editor.
#
# Build context MUST be the repository root (the Rust crates take path
# dependencies on ../../../engine/crates):
#
#   docker build -f server/Dockerfile -t cg-server .
#
# No copyrighted game files are baked in: mount Cgold.pff + Resource.pff
# at /assets (read-only) and persist server state at /data.

# ---- stage 1: pinned cargo-about audit tool ---------------------------
FROM debian:bookworm-slim AS cargo-about
ARG TARGETARCH=amd64
ARG CARGO_ABOUT_VERSION=0.9.3
ARG CARGO_ABOUT_X86_64_SHA256=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4
ARG CARGO_ABOUT_AARCH64_SHA256=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e
RUN set -eu; \
    case "${TARGETARCH}" in \
        amd64) triplet=x86_64-unknown-linux-musl; sha256="${CARGO_ABOUT_X86_64_SHA256}" ;; \
        arm64) triplet=aarch64-unknown-linux-musl; sha256="${CARGO_ABOUT_AARCH64_SHA256}" ;; \
        *) echo "unsupported cargo-about Docker architecture: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl; \
    rm -rf /var/lib/apt/lists/*; \
    curl -fsSL "https://github.com/EmbarkStudios/cargo-about/releases/download/${CARGO_ABOUT_VERSION}/cargo-about-${CARGO_ABOUT_VERSION}-${triplet}.tar.gz" -o /tmp/cargo-about.tar.gz; \
    echo "${sha256}  /tmp/cargo-about.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/cargo-about.tar.gz -C /usr/local/bin --strip-components=1 "cargo-about-${CARGO_ABOUT_VERSION}-${triplet}/cargo-about"

# ---- stage 2: web SPA -------------------------------------------------
FROM node:22-slim AS web
WORKDIR /build/web
COPY server/web/package.json server/web/package-lock.json ./
RUN npm ci
RUN npm audit
COPY server/web/ ./
RUN npm run build
# npm license audit + notices generation. The audit fails the image build
# if any production dependency carries a license outside the accepted set;
# the notices file ships in the final image beside the project LICENSE.
RUN npm run license-notices

# ---- stage 3: cg-server binary ----------------------------------------
# Rust version matches the repo-root rust-toolchain.toml pin; the bookworm
# variant is explicit because the runtime stage is debian:bookworm-slim and
# a newer-builder/older-runtime glibc mismatch would fail at runtime.
FROM rust:1.100.1-slim-bookworm AS rust
COPY --from=cargo-about /usr/local/bin/cargo-about /usr/local/bin/cargo-about
WORKDIR /build
# engine crates are path dependencies of the server workspace members.
COPY engine/Cargo.toml engine/Cargo.toml
COPY engine/crates engine/crates
# cg-core embeds the multiplayer aircraft roster verbatim at compile time.
COPY engine/helicopters.cfg engine/helicopters.cfg
COPY server/Cargo.toml server/Cargo.toml
COPY server/Cargo.lock server/Cargo.lock
COPY server/.cargo server/.cargo
COPY server/crates server/crates
COPY server/about.toml server/about.toml
COPY server/about.hbs server/about.hbs
WORKDIR /build/server
RUN cargo build --release --locked -p cg-server
RUN cargo about generate --workspace --locked --fail about.hbs -o /build/server-third-party-notices.html

# ---- stage 4: runtime --------------------------------------------------
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home /data cg \
    && mkdir -p /data /assets \
    && chown cg:cg /data
COPY --from=rust /build/build/target-server/release/cg-server /usr/local/bin/cg-server
COPY --from=web /build/web/dist /app/web/dist
COPY LICENSE /usr/share/doc/cg-server/LICENSE
COPY --from=rust /build/server-third-party-notices.html /usr/share/doc/cg-server/rust-third-party-notices.html
COPY --from=web /build/web/npm-third-party-notices.txt /usr/share/doc/cg-server/npm-third-party-notices.txt
USER cg
VOLUME ["/data"]
# /assets is mounted read-only with the retail PFF archives.
EXPOSE 8080/tcp 7777/tcp 7777/udp
ENTRYPOINT ["cg-server", "serve"]
CMD ["--data", "/data", "--assets", "/assets", \
     "--admin-bind", "0.0.0.0:8080", "--game-bind", "0.0.0.0:7777", \
     "--web-dir", "/app/web/dist"]
