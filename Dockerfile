# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p bridge-server \
    && cp target/release/bridge-server /bridge-server

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /bridge-server /bridge-server
# What only swgoh.gg served: retired datacrons, ability classes, release dates, unit power.
COPY data/archive.json.gz /data/archive.json.gz
ENV BRIDGE_ARCHIVE=/data/archive.json.gz
EXPOSE 3200
# The image has no shell or curl, so the binary checks its own running copy. Healthy means the
# static endpoints have been built from Comlink, which takes about 15 seconds after Comlink answers.
HEALTHCHECK --interval=30s --timeout=3s --start-period=60s --start-interval=1s --retries=3 \
    CMD ["/bridge-server", "--check"]
ENTRYPOINT ["/bridge-server"]
