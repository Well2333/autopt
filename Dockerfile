# ---- 前端构建 ----
FROM oven/bun:1 AS web
WORKDIR /web
COPY web/package.json web/bun.lock* ./
RUN bun install --frozen-lockfile || bun install
COPY web/ ./
RUN bun run build

# ---- 后端构建（前端产物嵌入二进制）----
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates/ ./crates/
# 前端产物放到 rust-embed 期望的位置
COPY --from=web /web/dist ./web/dist
RUN cargo build --release --bin autopt

# ---- 运行时 ----
FROM debian:bookworm-slim
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && arch="${TARGETARCH:-amd64}" \
    && curl -fsSL -o /usr/local/bin/cloudflared \
       "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-${arch}" \
    && chmod +x /usr/local/bin/cloudflared \
    && apt-get purge -y curl && apt-get autoremove -y \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /src/target/release/autopt /usr/local/bin/autopt
ENV AUTOPT_DATA_DIR=/data AUTOPT_ADDR=0.0.0.0:18723
VOLUME ["/data"]
EXPOSE 18723
ENTRYPOINT ["autopt"]
