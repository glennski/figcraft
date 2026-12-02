# reissbrett-server in a container, with the web editor and reissbrett-cli. How to run it:
# packaging/server/README.md (the server: docs/server.md). Build from the repository root:
#
#   docker build -f packaging/server/Dockerfile -t reissbrett-server .
#
# Three stages: the web client (trunk, wasm), the server and the CLI (cargo), and a small image
# with only the results. The image runs as an unprivileged user, keeps its files in the /data
# volume and reads /etc/reissbrett-server/server.toml: it listens on 0.0.0.0:47900, keeps its data
# in /data and serves the web client from /srv/reissbrett-web, which turns accounts on (the first
# start prints a setup token to the log). Mount your own server.toml without `web_dir` to run the
# plain collaboration server as before. `docker stop` sends SIGTERM: the server saves open files
# and stops gracefully.
#
# Fonts: Reissbrett embeds the optional craft-fonts checkout (CRAFT_FONTS_DIR, see .cargo/config.toml).
# The browser has no system fonts, so the web editor can't draw text without it. Pass a checkout of
# storytold/craft-fonts as a named build context (the release workflow does):
#
#   docker build -f packaging/server/Dockerfile --build-context craft-fonts=../craft-fonts ...
#
# Without it the context is empty and the build carries on with the fonts egui ships.
FROM scratch AS craft-fonts

# --- the web client ---------------------------------------------------------------------------
FROM rust:1-bookworm AS web
# Pin with --build-arg TRUNK_VERSION=x.y.z; trunk fetches wasm-bindgen and wasm-opt itself.
ARG TRUNK_VERSION=
RUN rustup target add wasm32-unknown-unknown \
 && cargo install trunk --locked ${TRUNK_VERSION:+--version "$TRUNK_VERSION"}
WORKDIR /src
COPY . .
COPY --from=craft-fonts / /craft-fonts
ENV CRAFT_FONTS_DIR=/craft-fonts
# Writes /src/dist/web (Trunk.toml: dist = "../../dist/web").
RUN cd apps/reissbrett-web && trunk build --release

# --- the server and the command line ----------------------------------------------------------
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
COPY --from=craft-fonts / /craft-fonts
ENV CRAFT_FONTS_DIR=/craft-fonts
RUN cargo build --release --locked -p reissbrett-server -p reissbrett-cli \
 && mkdir -p /out/data \
 && printf 'listen = "0.0.0.0:47900"\ndata = "/data"\nweb_dir = "/srv/reissbrett-web"\n' > /out/server.toml

# --- the image --------------------------------------------------------------------------------
# glibc and libgcc only, no shell; "nonroot" is uid 65532.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/reissbrett-server /usr/local/bin/reissbrett-server
COPY --from=build /src/target/release/reissbrett-cli /usr/local/bin/reissbrett-cli
COPY --from=build /out/server.toml /etc/reissbrett-server/server.toml
COPY --from=web /src/dist/web /srv/reissbrett-web
COPY --from=build --chown=nonroot:nonroot /out/data /data
USER nonroot
VOLUME /data
EXPOSE 47900
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/reissbrett-server", "--config", "/etc/reissbrett-server/server.toml"]
