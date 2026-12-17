# syntax=docker/dockerfile:1
# 推荐流后台的运行镜像。构建上下文是仓库根目录：
#   docker build -f backend/deploy/Dockerfile -t hentai-park-backend:local .
ARG NODE_IMAGE=node:24.22.3-bookworm-slim
ARG RUST_IMAGE=rust:1.97.1-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

# 插件运行时的垫片文件：与各客户端用同一个脚本生成。产物是纯脚本，在构建机的架构上生成即可。
FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS polyfills
WORKDIR /repo
RUN npm install --global pnpm@10.33.2
COPY clients/web ./clients/web
RUN pnpm --dir clients/web --filter @hentai-park/source-runner... install --frozen-lockfile \
 && node clients/web/scripts/build-polyfills.mjs /out/park_polyfills.js

# 前端页面：构建出固定的页面、脚本和样式。同样是纯静态产物。
FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS web
WORKDIR /repo/backend/web
COPY backend/web/package.json backend/web/package-lock.json ./
RUN npm ci
COPY backend/web ./
# 部署改过的版本时，把这里换成你公开源代码的地址（AGPL 要求向使用者提供）。
ARG SOURCE_URL=""
RUN VITE_SOURCE_URL="$SOURCE_URL" npm run build

FROM ${RUST_IMAGE} AS build
WORKDIR /repo
COPY pubspec.yaml ./
COPY assets ./assets
COPY clients/web/packages/domain-model/src/block-vocabulary.json ./clients/web/packages/domain-model/src/block-vocabulary.json
COPY native ./native
COPY backend ./backend
# 只构建正式入口：演示用的固定数据源和宽松地址规则（demo 特性）不进镜像。
RUN cargo build --manifest-path backend/Cargo.toml --release --locked --bin park-backend

FROM ${RUNTIME_IMAGE} AS runtime
ARG APT_MIRROR=""
RUN if [ -n "$APT_MIRROR" ] && [ -f /etc/apt/sources.list.d/debian.sources ]; then sed -i "s|deb.debian.org|$APT_MIRROR|g" /etc/apt/sources.list.d/debian.sources; fi \
 && apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin park \
 && mkdir -p /data \
 && chown park:park /data
COPY --from=build /repo/backend/target/release/park-backend /usr/local/bin/park-backend
COPY --from=build /repo/assets/sources /opt/park/sources
COPY --from=build /repo/assets/tag_translations /opt/park/tag_translations
COPY --from=polyfills /out/park_polyfills.js /opt/park/park_polyfills.js
COPY --from=web /repo/backend/web/dist /opt/park/web
COPY LICENSE /opt/park/LICENSE
ENV PARK_BACKEND_LISTEN=0.0.0.0:8787 \
    PARK_BACKEND_DATA_DIR=/data \
    PARK_BACKEND_SOURCES_DIR=/opt/park/sources \
    PARK_BACKEND_POLYFILLS=/opt/park/park_polyfills.js \
    PARK_BACKEND_TAG_PACKS_DIR=/opt/park/tag_translations \
    PARK_BACKEND_WEB_DIR=/opt/park/web \
    PARK_BACKEND_LOG_FORMAT=json
USER park
VOLUME ["/data"]
EXPOSE 8787
# 镜像里没有 curl：健康检查用程序自带的子命令，它向本机的 /readyz 发一次请求。
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 CMD ["/usr/local/bin/park-backend", "healthcheck"]
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/park-backend"]
