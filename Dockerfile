# The quality module's image (core decision 0107): quality-server and the
# people's web it serves under /quality/ (QUALITY_WEB_DIR's default), on a
# distroless, non-root base. Build context: the repository's root:
#   docker build -t quality .
FROM node:22-slim AS web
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

FROM rust:1.90-bookworm AS builder
WORKDIR /app
COPY . .
RUN cargo build --release --locked -p quality-server --bin quality-server

FROM gcr.io/distroless/cc-debian12:nonroot AS runtime
COPY --from=builder /app/target/release/quality-server /usr/local/bin/quality-server
COPY --from=web /app/apps/web/dist /usr/share/quality/web
USER nonroot
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/quality-server"]
CMD ["serve"]
