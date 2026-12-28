# The quality module's image (core decision 0107): quality-server and the
# people's web it serves under /quality/ (QUALITY_WEB_DIR's default), on a
# distroless, non-root base. Build context: the repository's root:
#   docker build -t quality .
FROM node:22-slim@sha256:bb1bfa8eeb0ecbb463fc52f1b689d147b73f53cc57ab6cf0d22eb27504e27070 AS web
RUN corepack enable
WORKDIR /app
COPY . .
RUN pnpm install --frozen-lockfile
ARG APP_VERSION=""
ARG APP_COMMIT=""
ENV APP_VERSION=$APP_VERSION APP_COMMIT=$APP_COMMIT
# The web shows version.txt unless the release passes APP_VERSION.
RUN APP_VERSION="${APP_VERSION:-$(tr -d '[:space:]' <version.txt)}" pnpm run build
# Readable by the runtime's non-root user, whatever the checkout's modes
# (a 0640 icon.svg was served as index.html).
RUN chmod -R a+rX /app/apps/web/dist

FROM rust:1.90-bookworm@sha256:3914072ca0c3b8aad871db9169a651ccfce30cf58303e5d6f2db16d1d8a7e58f AS builder
WORKDIR /app
COPY . .
RUN cargo build --release --locked -p quality-server --bin quality-server \
 && mkdir -p /spool && chown 65532:65532 /spool

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS runtime
COPY --from=builder /app/target/release/quality-server /usr/local/bin/quality-server
COPY --from=web /app/apps/web/dist /usr/share/quality/web
# Files being landed and converted (decision 0114): the compose's volume
# `spool` takes this folder's owner when it is new.
COPY --from=builder --chown=65532:65532 /spool /var/spool/quality
USER nonroot
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/quality-server"]
CMD ["serve"]
