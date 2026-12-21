# 推荐流后台

[硬性规则](#硬性规则不中转) · [现在有什么](#现在有什么) · [目录](#目录) · [本地运行](#本地运行) · [本机演示](#本机演示) · [检查](#检查) · [依赖](#依赖)

推荐流（首页格子流和上下滑的沉浸模式两种看法）的统一后台和它的 Web 前端。后台用 Rust 编写，数据存 PostgreSQL；它复用仓库的站点插件和插件运行时取列表与播放地址，自己只向用户发页面、接口数据和跳转。前端在 `web/`，由后台一并提供。

专题文档：[不中转规则](docs/NO_RELAY.md) · [新源准入手册](docs/ADMISSION.md) · [推荐](docs/RECOMMEND.md) · [部署](docs/DEPLOYMENT.md) · [接口](docs/API.md)。

## 硬性规则：不中转

视频、音频和原图永不经过后台。用户的浏览器自己向源站取内容；做不到的源，宁可不展示。

- 后台发出的每一个响应都要过出口检查：内容类型白名单、体积上限、正文特征识别，不发分段内容，不做协议升级。违规的响应一个字节也发不出去，并且计数告警。
- 播放地址只以一条 302 跳转交给浏览器（`/media/play/{id}`），跳转没有正文。按源打开“拼清单”时另发一份分片地址表（只有地址，默认关闭，见[不中转规则](docs/NO_RELAY.md)）。
- 每个新源默认是“待检查”。只有在真实浏览器里测过、确认能直连（或能嵌入源站播放器）之后才会准入；测不过的源不展示。
- 数据库只存文字、地址和计数，没有任何能放媒体内容的列。

规则的完整表述、每一道关卡和对应的测试见[不中转规则](docs/NO_RELAY.md)。

## 现在有什么

| 能力 | 说明 |
| --- | --- |
| 出口检查 | 全部路由登记在一张表里，各自声明内容类别；检查对整个应用生效 |
| 新源准入 | 直连检查页（真机或自动化浏览器）、判定规则、按“源 × 内容部分 × 浏览器类别”记录的能力表、准入与停用 |
| 播放跳转入口 | 取地址、大家共用的地址缓存与到期管理、失效上报后重取、地址安全规则 |
| 抓取与收录 | 定时或手动抓取已准入源的默认列表、热门榜和最新列表，收录标题、封面地址、时长、源站标签、作者；内容底线过滤（只拦未成年人和换脸等冒用真人的内容两类） |
| 标签 | 源站标签归一成统一的中文标签；按规则补出地区、肤色和画面方向 |
| 推荐 | 画像只存在浏览器里，随请求带上；自适应排序，三档推荐强度；新用户先看各分类、各网站的热门；不爱点的分类被边缘化，偶尔拿一条接近兴趣的来试水。见[推荐](docs/RECOMMEND.md) |
| 三种看法 | 能直接播的直接播；不能的嵌入源站自己的播放器；再不行只展示封面，给去源站的链接（电脑上在旁边开一个小窗，不离开本站） |
| Web 前端 | 格子流（每格标类型、悬停预览）、沉浸模式、详情与播放、漫画阅读、小说阅读、搜索、收藏与历史、设置。手机优先，电脑同样可用 |
| 封面识别 | 配置了模型服务后，让便宜的图像模型看封面，补出地区、肤色和看得见的标签；看起来像未成年人的直接不展示。有每轮和每天的上限。见[推荐](docs/RECOMMEND.md#封面识别) |
| 小说 | 正文是文字，由后台取来存下再发；后台确认取得到正文才准入。没有封面的显示文字封面 |
| 封面小图 | 后台给每张封面存一份压缩过的小图（不超过 120 KiB）再发；可以设成只给浏览器取不到封面的源存。见[不中转规则](docs/NO_RELAY.md#封面小图) |
| 没有封面的视频 | 能直接播的视频没有封面也展示：格子进入视野时，浏览器自己向源站取正片开头，静音放 4 秒，把画面留下当封面。后台只给跳转，不下载视频 |
| 管理与监控 | 管理接口（口令）、总览、出口计数、Prometheus 指标 |
| 部署 | 容器镜像（含前端页面）、Compose 编排、健康检查、干净停机 |

还没有做的：

- **账号和邀请码。** 收藏、历史和画像目前只存在各自的浏览器里。
- **按失败率自动停用源。**

## 目录

| 路径 | 内容 |
| --- | --- |
| `src/egress.rs` | 出口检查 |
| `src/http/` | 路由表与各接口；`mod.rs` 的 `route_table()` 是全部路由的唯一来源 |
| `src/probe/` | 直连检查的取样、判定（`classify.rs`）与准入 |
| `src/play.rs`、`src/hls.rs` | 取播放地址与缓存；播放清单文本的解析 |
| `src/open.rs` | 打开作品：详情、分集、嵌入页与作品页链接、漫画页的图片地址、小说正文 |
| `src/vision/` | 封面识别：提问、读回答、写入结论（`mod.rs`）和模型服务的客户端（`client.rs`）；可挑的标签在 `policy/vision_tags.txt` |
| `src/thumbs.rs` | 封面小图：取封面、缩小、重新编码、存盘 |
| `src/recommend/` | 推荐的计算（纯函数，不碰数据库和网络） |
| `src/tags.rs` | 标签归一与规则补全（别名表和规则在 `policy/tag_aliases.txt`、`policy/facet_rules.txt`） |
| `src/web.rs` | 把前端的构建产物读进内存 |
| `src/crawl.rs`、`src/content_policy.rs` | 抓取收录与内容底线（词表在 `policy/blocked_terms.txt`） |
| `src/host/` | 插件运行时的接入（`catalog.rs`）和演示用的固定数据源（`fixture.rs`，仅 `demo` 特性） |
| `src/store/`、`migrations/` | 数据库存取与表结构 |
| `assets/probe/` | 直连检查页 |
| `probe/` | 自动运行器、本机模拟源站、端到端测试和本机演示（Node.js） |
| `web/` | Web 前端（Vite + Preact + TypeScript）和它的端到端测试（`web/e2e/`） |
| `tests/` | 集成测试：不中转（`no_relay.rs`）、准入流程（`flow.rs`）、推荐与打开作品（`recommend.rs`）、真实插件包（`catalog.rs`）、正式入口（`entry.rs`） |
| `deploy/` | 容器镜像与 Compose 编排 |

## 本地运行

需要 Rust 1.89 以上、PostgreSQL 16，以及生成插件运行时垫片文件用的 Node.js 24.22.3 和 pnpm 10.33.2。在仓库根目录：

```sh
pnpm --dir clients/web --filter @hentai-park/source-runner... install --frozen-lockfile
node clients/web/scripts/build-polyfills.mjs backend/data/park_polyfills.js
```

然后在 `backend/` 下启动。配置全部来自环境变量，完整列表见[部署](docs/DEPLOYMENT.md#配置)。

```sh
export PARK_BACKEND_DATABASE_URL=postgres://用户:口令@127.0.0.1:5432/park
export PARK_BACKEND_POLYFILLS=data/park_polyfills.js
export PARK_BACKEND_ADMIN_TOKEN=$(openssl rand -hex 32)
cargo run
```

启动时自动迁移数据库，并把 `assets/sources/` 里的插件登记为“待检查”。此时推荐流是空的；按[新源准入手册](docs/ADMISSION.md)逐个检查并准入之后才有内容。

要带上界面，先构建前端，再让后台指向构建产物：

```sh
cd web
npm ci
npm run build
cd ..
export PARK_BACKEND_WEB_DIR=web/dist
cargo run
```

改界面时用 `npm run dev`（在 `web/` 下）：它起一个开发服务器，把接口和播放入口转给本机 8787 端口上的后台。

## 本机演示

不接触任何真实站点，把准入和不中转完整走一遍：本机模拟源站（六种常见的源站规则）+ 演示后台 + 自动化浏览器。

```sh
cd backend
cargo build --features demo
cd probe
npm ci
npx playwright install chromium
export PARK_BACKEND_TEST_DATABASE_URL=postgres://用户:口令@127.0.0.1:5432/postgres
npm run demo
```

演示会建一个临时数据库，结束时删除。它逐个检查六个模拟源、准入能看的、在真实浏览器里经跳转入口播放一段视频，最后打印这次演示的账：视频字节由谁发出、带没带来路、后台自己发出了多少字节、出口检查拦下了多少。走完后保持运行，可以在本机浏览器里打开它给出的检查页亲手试一遍；加 `-- --exit` 则走完就退出。

## 检查

```sh
cd backend
cargo fmt --check
cargo clippy --locked --features demo --all-targets -- -D warnings
cargo clippy --locked --lib --bin park-backend -- -D warnings
cargo test --locked --features demo
cargo build --locked --features demo --bin park-backend-demo
cd probe
npm test
cd ../web
npm ci
npm run build
npm test
```

`web/` 的测试用的是 `probe/` 里装的那份自动化浏览器，所以要先在 `probe/` 下执行过 `npm ci`。

需要数据库、垫片文件或浏览器的测试，在缺少条件时默认跳过并说明原因。持续集成（`.github/workflows/backend-ci.yml`）设置了三个“必须运行”的变量，缺条件直接失败。

| 变量 | 作用 |
| --- | --- |
| `PARK_BACKEND_TEST_DATABASE_URL` | 测试用的 PostgreSQL 服务地址；每个测试建一个临时库，结束时删除 |
| `PARK_BACKEND_TEST_POLYFILLS` | 垫片文件的路径；设置后用仓库里真实的插件包做装载测试 |
| `PARK_BACKEND_DEMO_BIN` | 演示后台可执行文件的位置，默认 `target/debug/park-backend-demo` |
| `PARK_BACKEND_REQUIRE_DB`、`PARK_BACKEND_REQUIRE_RUNTIME`、`PARK_BACKEND_REQUIRE_E2E` | 设为 `1` 时，对应的条件缺失算失败而不是跳过 |

测试不访问任何真实站点：涉及源站的部分都由本机模拟源站或固定数据承担。真实站点的检查只在准入流程里、由操作的人发起。

## 依赖

`backend/` 是独立的 Cargo 工作区，有自己的 `Cargo.lock`，以路径依赖的方式使用 `native/park-net` 和 `native/park-runtime`。这样不改动仓库根目录的 `Cargo.toml` 与 `Cargo.lock`，同步上游时不产生冲突。

共享核心用到的依赖，版本与根目录的 `Cargo.lock` 保持一致；后台自己多出来的只有数据库、日志等包。上游更新了根目录的锁文件后，用 `cargo update -p 包名 --precise 版本` 让 `backend/Cargo.lock` 跟上，再跑一遍上面的检查。

持续集成和容器镜像固定使用同一个 Rust 版本（工作流里的 `RUST_VERSION` 与 `deploy/Dockerfile` 的 `RUST_IMAGE`），升级时两处一起改。
