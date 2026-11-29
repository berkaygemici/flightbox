# flightbox: one binary (web UI embedded) on a slim Debian base.
FROM node:22-bookworm-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json web/.npmrc ./
RUN npm ci --no-audit --no-fund
COPY web ./
RUN npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
# Keep the build gentle on small machines.
ARG JOBS=4
ENV CARGO_BUILD_JOBS=$JOBS
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY --from=web /web/dist ./web/dist
# Integration tests are not part of the image; the crate builds without them.
RUN mkdir -p tests && cargo build --release --locked --bin flightbox && strip target/release/flightbox

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home /data flightbox && mkdir -p /data && chown flightbox /data
COPY --from=build /src/target/release/flightbox /usr/local/bin/flightbox
USER flightbox
ENV FLIGHTBOX_DATA=/data FLIGHTBOX_LISTEN=0.0.0.0:8899
EXPOSE 8899
VOLUME /data
# bash, not sh: /dev/tcp is a bash feature, and Debian's sh (dash) reported the service unhealthy forever.
HEALTHCHECK --interval=30s --timeout=5s CMD ["/bin/bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8899 && printf 'GET /health HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q ok <&3"]
ENTRYPOINT ["flightbox"]
CMD ["serve"]
