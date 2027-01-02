# Site: prerendered by vite-react-ssg.
FROM node:22-slim AS web
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY index.html vite.config.ts tsconfig*.json ./
COPY src ./src
COPY public ./public
RUN npm run build

# Server. The dependencies need Rust 1.89 or newer.
FROM rust:1.91-slim-bookworm AS server
WORKDIR /app
COPY server/Cargo.toml server/Cargo.lock ./
COPY server/src ./src
COPY server/migrations ./migrations
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libvips-tools rclone sqlite3 wget \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home app \
    && mkdir /data && chown app /data
COPY --from=server /app/target/release/portfolio-server /usr/local/bin/
COPY --from=web /app/dist /app/dist
ENV HOST=0.0.0.0 PORT=3000 DB_PATH=/data/portfolio.db STATIC_DIR=/app/dist HOME=/tmp
USER app
EXPOSE 3000
CMD ["portfolio-server"]
