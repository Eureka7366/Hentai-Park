# 部署

[需要什么](#需要什么) · [用 Compose 部署](#用-compose-部署) · [配置](#配置) · [反向代理与访问范围](#反向代理与访问范围) · [上线核对](#上线核对) · [资源占用](#资源占用) · [数据与备份](#数据与备份) · [监控](#监控) · [升级与插件更新](#升级与插件更新) · [不用容器](#不用容器)

后台只发页面、接口数据和跳转，媒体内容全部在用户的浏览器和源站之间，所以一台小型服务器就够。这份文档讲怎么把它跑起来；规则见[不中转规则](NO_RELAY.md)，上线后怎么让源出现在推荐流里见[新源准入手册](ADMISSION.md)。

## 需要什么

- 一台 Linux 服务器，装有 Docker Engine 和 Compose v2。也可以[不用容器](#不用容器)。
- 一个域名，以及负责 HTTPS 的反向代理。直连检查和正式使用都要在 HTTPS 下进行。
- 服务器要能访问各个源站：后台靠它取列表和播放地址。访问不了时给后台配一个上游代理（`PARK_BACKEND_PROXY`）。这只是后台取文字用的通道；用户的浏览器始终自己直连源站，不经过这台服务器，也不经过这个代理。

## 用 Compose 部署

在仓库根目录：

```sh
cp backend/deploy/.env.example backend/deploy/.env
```

在 `backend/deploy/.env` 里填两个口令：`POSTGRES_PASSWORD`（只用字母和数字，`openssl rand -hex 24`）和 `PARK_BACKEND_ADMIN_TOKEN`（至少 24 个字符，`openssl rand -hex 32`）。这个文件已被 Git 忽略，不要提交。然后：

```sh
docker compose -f backend/deploy/compose.yaml up -d --build
```

```sh
docker compose -f backend/deploy/compose.yaml ps
```

镜像分四步构建：生成插件运行时的垫片文件、构建前端页面、编译后台、组装运行镜像。运行镜像里只有后台程序、前端页面、插件包、标签词包和垫片文件，以非特权用户运行，不含演示用的固定数据源。

前端的“关于”里有一条源代码链接（AGPL 要求向使用者提供源代码）。部署的是改过的版本时，构建时用 `--build-arg SOURCE_URL=你的仓库地址` 指到你公开的那份。第一次构建要编译全部依赖，需要一些时间。

编排里有两个服务：`backend` 和 `db`（PostgreSQL 16）。后台的端口默认只绑定在本机的 `127.0.0.1:8787`，由本机的反向代理转进来。数据库不对外暴露端口。

持续集成（`.github/workflows/backend-ci.yml` 的 `image` 任务）会构建这个镜像并用 Compose 启动一次。它还没有在你的仓库里跑过的话，第一次部署时按[上线核对](#上线核对)逐条确认。

## 配置

后台的配置全部来自环境变量。空值等同于没有设置。配置有误时后台拒绝启动，日志里会指出是哪个变量。

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `PARK_BACKEND_DATABASE_URL` | 必填 | PostgreSQL 地址，以 `postgres://` 开头 |
| `PARK_BACKEND_POLYFILLS` | 必填，镜像里已设置 | 插件运行时垫片文件的路径 |
| `PARK_BACKEND_ADMIN_TOKEN` | 不设置 | 管理口令，至少 24 个字符。不设置时管理接口和监控指标表现为不存在，新源无法准入 |
| `PARK_BACKEND_LISTEN` | `127.0.0.1:8787`，镜像里是 `0.0.0.0:8787` | 监听的地址和端口 |
| `PARK_BACKEND_DATA_DIR` | `data`，镜像里是 `/data` | 插件运行时的数据目录；封面小图在它下面的 `thumbs/` |
| `PARK_BACKEND_SOURCES_DIR` | `../assets/sources`，镜像里是 `/opt/park/sources` | 插件包目录 |
| `PARK_BACKEND_WEB_DIR` | 不设置，镜像里是 `/opt/park/web` | 前端页面的构建产物目录（`backend/web/dist`）。不设置时后台只有接口，没有界面 |
| `PARK_BACKEND_TAG_PACKS_DIR` | `../assets/tag_translations`，镜像里是 `/opt/park/tag_translations` | 标签词包目录，用来把源站标签归一成中文。目录不存在时只用内置的别名表 |
| `PARK_BACKEND_PROXY` | 不设置 | 后台访问源站用的上游代理，`http://` 或 `https://` 地址，只支持 CONNECT 代理 |
| `PARK_BACKEND_ADULT_CONFIRMED` | `0` | 设为 `1` 表示运营方确认这是只给成年人用的内部服务。声明了“访问确认”的站点需要它才能取到列表 |
| `PARK_BACKEND_CRAWL_INTERVAL_SECS` | `1800` | 两轮定时抓取的间隔秒数。`0` 为关闭，最短 300，最长 7 天 |
| `PARK_BACKEND_CRAWL_PAGES` | `1` | 定时抓取每个源翻几页，1 到 5 |
| `PARK_BACKEND_HOST_CONCURRENCY` | `4` | 同时进行的插件调用数，1 到 32。它决定后台同时向源站发起多少个请求 |
| `PARK_BACKEND_THUMBS_PER_ROUND` | `200` | 每轮定时抓取之后最多做几张封面小图，0 到 5000；0 表示不自动做（已有的照常发） |
| `PARK_BACKEND_THUMBS_MAX_MB` | `2048` | 封面小图最多占多少磁盘（MiB），到了就不再做新的 |
| `PARK_BACKEND_VISION_BASE` | 无 | 封面识别用的模型服务地址：OpenAI 兼容接口，HTTPS，写到 `/v1` 为止。和下面两项要么都设，要么都不设；不设就不做封面识别。见[封面识别](RECOMMEND.md#封面识别) |
| `PARK_BACKEND_VISION_KEY` | 无 | 模型服务的密钥。只发往上面那个地址，不进日志 |
| `PARK_BACKEND_VISION_MODEL` | 无 | 模型的名字，要能看图 |
| `PARK_BACKEND_VISION_PER_ROUND` | `100` | 每轮定时抓取之后最多让模型看几张封面，0 到 2000；0 表示不自动做 |
| `PARK_BACKEND_VISION_DAILY_MAX` | `1000` | 一天最多让模型看几张封面。这是花费的总闸 |
| `PARK_BACKEND_THUMBS_ALL` | `1` | `1`：所有作品的封面都存一份小图、都由后台发，加载更稳；列表的图片流量会全部落在后台上（一屏 30 格约 1 MiB，浏览器会长期缓存）。小图还没做出来的作品，封面暂时由浏览器直接向源站取。`0`：只给浏览器取不到封面的源存小图，其余封面一直由浏览器直接向源站取，后台带宽紧张时用 |
| `PARK_BACKEND_DB_CONNECTIONS` | `10` | 数据库连接池的大小，1 到 200 |
| `PARK_BACKEND_LOG` | `info` | 日志级别：`error`、`warn`、`info`、`debug` |
| `PARK_BACKEND_LOG_FORMAT` | 文本，镜像里是 `json` | 设为 `json` 时每行一条 JSON |

开关类的变量接受 `1`、`true`、`yes` 和 `0`、`false`、`no`。

定时抓取只对已经在[准入手册](ADMISSION.md#八打开定时抓取)里逐个打开的源生效，并且一个一个抓，不并发。

出口检查的内容类型白名单和体积上限是代码里的常量，没有对应的配置项。

Compose 另外用到几个变量，同样写在 `backend/deploy/.env` 里：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `POSTGRES_PASSWORD` | 必填 | 数据库口令。会拼进数据库地址，只用字母和数字 |
| `PARK_BACKEND_BIND_IP` | `127.0.0.1` | 后台端口绑定在宿主机的哪个地址上 |
| `PARK_BACKEND_PORT` | `8787` | 宿主机上的端口 |
| `PARK_BACKEND_IMAGE` | `hentai-park-backend:local` | 镜像名。使用预先构建好的镜像时改这里 |

## 反向代理与访问范围

反向代理只做两件事：终结 HTTPS，把请求原样转给后台。以 Caddy 为例：

```
park.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

nginx：

```nginx
server {
    listen 443 ssl;
    server_name park.example.com;
    # ssl_certificate 与 ssl_certificate_key 按你的证书填写。

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_set_header Host $host;
    }
}
```

不要在反向代理上做下面这些事，它们等于绕开出口检查做中转：

- 配置任何指向源站的转发规则，包括“图片加速”“视频加速”一类的路径改写。
- 对源站地址开启缓存。
- 让代理替用户跟随后台回的 302 跳转再把内容取回来（例如 nginx 里用 `proxy_intercept_errors` 加 `error_page 302` 接管跳转）。跳转必须原样交给浏览器。

**访问范围。** 第一期没有账号体系：能打开这个域名的人都能看到推荐流。需要限制范围时在反向代理上做，例如只允许指定的来源地址，或者放在内网与 VPN 之后。管理接口（`/api/v1/admin/` 与 `/metrics`）除了口令之外，建议在反向代理上再限制来源地址，或者干脆不对外转发，改为在服务器上通过 `http://127.0.0.1:8787` 调用。直连检查页（`/probe`）要让参与检查的设备打得开。

后台自身不做限速。公开接口建议在反向代理上按来源地址限速。

## 上线核对

下面用 `$BASE` 表示正式地址，`$TOKEN` 表示管理口令。

```sh
curl -fsS "$BASE/readyz"
```

应当返回 `{"status":"ready"}`。它同时说明数据库连得上。

```sh
curl -fsS -H "Authorization: Bearer $TOKEN" "$BASE/api/v1/admin/summary"
```

`sources.present` 是装载的插件数，`sources.by_status` 里全部是 `pending`，`egress.violations_total` 是 0。此时推荐流是空的，这是预期的：

```sh
curl -fsS "$BASE/api/v1/feed"
```

打开 `$BASE/` 应当看到年龄确认页；确认之后首页是空的，提示暂时没有可以看的内容。准入第一个源之后这里才有东西。

确认后台不发分段内容：下面这条应当返回 200（不是 206），并带有 `accept-ranges: none`。

```sh
curl -sS -o /dev/null -D - -H "Range: bytes=0-99" "$BASE/probe/probe.js"
```

确认管理接口没有口令进不去：下面这条应当返回 401。

```sh
curl -sS -o /dev/null -w "%{http_code}\n" "$BASE/api/v1/admin/summary"
```

之后按[新源准入手册](ADMISSION.md)逐个检查并准入源。

## 资源占用

下面是开发机（x86-64，发布构建，装载仓库当前的 102 个插件）上的实测，用来估算规格，不是保证值。

| 项目 | 实测 |
| --- | --- |
| 后台程序 | 约 23 MB |
| 启动到开始监听 | 约 4.4 秒，含数据库迁移和装载插件包 |
| 空闲时的内存 | 约 29 MB |
| 运行时数据目录 | 约 2.4 MB |

抓取和取播放地址时，内存和处理器占用随同时进行的插件调用数（默认 4）上升；这部分没有做过压力测量，上线后以监控为准。

带宽方面，后台发出的只有页面、接口数据和没有正文的跳转，每类响应都有上限（见[不中转规则](NO_RELAY.md#二出口检查)）。视频、音频和图片的流量不经过这台服务器。

## 数据与备份

**数据库**里是全部业务数据：源与准入状态、能力表、作品目录（标题、封面地址、标签、作者）、播放地址缓存、检查记录、抓取记录和播放计数。没有任何媒体内容。

备份：

```sh
docker compose -f backend/deploy/compose.yaml exec -T db pg_dump -U park --clean --if-exists park | gzip > park-backup.sql.gz
```

恢复时先停后台，导入，再启动。备份里带有“先删除同名的表”的语句，所以可以直接导入正在使用的库：

```sh
docker compose -f backend/deploy/compose.yaml stop backend
```

```sh
gunzip -c park-backup.sql.gz | docker compose -f backend/deploy/compose.yaml exec -T db psql -U park -d park -v ON_ERROR_STOP=1 --single-transaction
```

```sh
docker compose -f backend/deploy/compose.yaml start backend
```

**运行时数据目录**（`backend-data` 卷）里是插件运行时的登记表、后台访问各站点时积累的匿名会话，以及封面小图（`thumbs/`，一张平均二三十 KiB，默认最多占 2 GiB）。它不需要备份：丢失后启动时会重建，代价是各站点的会话要重新建立、小图要重新做。但如果数据库是从备份恢复的而小图目录是空的，数据库里“已有小图”的记录就对不上文件，恢复后执行一次 `update items set thumb_state = '', thumb_bytes = 0;`，小图会在之后的抓取轮次里补回来。

备份文件和运行时数据目录里有源站地址与会话信息，按私密数据保管，不要放进仓库或公开的位置。

数据量的走向：

| 数据 | 处理 |
| --- | --- |
| 播放地址缓存 | 到期即清，每 10 分钟清一次 |
| 抓取记录 | 保留 30 天；更早的只留每个源最近的一条 |
| 作品目录 | 只增不减，随收录量增长。每条是一行文字 |
| 检查记录、播放计数 | 保留。检查由人发起，播放计数每个源每类浏览器每天一行，量都很小 |

## 监控

| 检查 | 用法 |
| --- | --- |
| `GET /healthz` | 进程活着就返回 200 |
| `GET /readyz` | 数据库连得上才返回 200，否则 503。容器的健康检查用的就是它 |
| `GET /metrics` | Prometheus 文本格式，需要管理口令 |

Prometheus 的抓取配置：

```yaml
scrape_configs:
  - job_name: park-backend
    metrics_path: /metrics
    authorization:
      type: Bearer
      credentials_file: /etc/prometheus/park-admin-token
    static_configs:
      - targets: ['127.0.0.1:8787']
```

必须设置的告警只有一条：`park_backend_egress_violations_total` 出现任何增长。它意味着有响应被出口检查拦下，对应的日志是一条 `egress_violation`，`GET /api/v1/admin/egress` 能看到最近被拦下的路径和原因。

```yaml
- alert: ParkBackendEgressViolation
  expr: increase(park_backend_egress_violations_total[10m]) > 0
  labels:
    severity: critical
```

日志写到标准错误。值得关注的几条：

| 日志 | 含义 |
| --- | --- |
| `egress_violation` | 有响应被出口检查拦下 |
| “这些源的插件更新了，需要重新做直连检查” | 启动时发现插件有更新，要按准入手册重测 |
| “这些已准入的源被停用” | 插件被移除或不再符合收录范围 |
| “抓取失败” | 某个源这一轮没抓到，通常是源站不可达或插件过期 |

定期拿服务器网卡的出站流量和出口计数对账，做法见[不中转规则](NO_RELAY.md#监控与对账)。

## 升级与插件更新

插件包和后台程序一起打在镜像里，只在启动时装载。更新插件或升级后台都是同一个动作：取到新版本的仓库，重新构建并重启。

```sh
docker compose -f backend/deploy/compose.yaml up -d --build
```

启动时后台自动完成数据库结构的迁移，并把插件包同步进数据库：

- 新插件登记为“待检查”。
- 内容有变化的插件，源保持原状态并标为需要重测。
- 被移除或不再符合收录范围的已准入源立即停用。

升级之前先备份数据库。迁移只向前进行；要退回旧版本，用旧镜像加上升级前的备份。

停止服务：

```sh
docker compose -f backend/deploy/compose.yaml stop
```

后台收到停止信号后不再接新请求，等手头的请求结束再退出，退出码是 0。

## 不用容器

需要 Rust 1.89 以上、Node.js 24.22.3、pnpm 10.33.2 和一个 PostgreSQL 16。在仓库根目录生成垫片文件并编译：

```sh
pnpm --dir clients/web --filter @hentai-park/source-runner... install --frozen-lockfile
```

```sh
node clients/web/scripts/build-polyfills.mjs backend/data/park_polyfills.js
```

```sh
cargo build --manifest-path backend/Cargo.toml --release --locked --bin park-backend
```

前端页面单独构建（Node.js 22.2 以上即可），产物在 `backend/web/dist`：

```sh
npm --prefix backend/web ci
```

```sh
npm --prefix backend/web run build
```

后台的产物是 `backend/target/release/park-backend`。运行时它需要：垫片文件、插件包目录（仓库的 `assets/sources/`）和一个可写的数据目录，路径分别由 `PARK_BACKEND_POLYFILLS`、`PARK_BACKEND_SOURCES_DIR` 和 `PARK_BACKEND_DATA_DIR` 指定；要界面的话再用 `PARK_BACKEND_WEB_DIR` 指向前端的构建产物，用 `PARK_BACKEND_TAG_PACKS_DIR` 指向仓库的 `assets/tag_translations/`。一个 systemd 单元的例子：

```ini
[Unit]
Description=Hentai Park backend
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
User=park
EnvironmentFile=/etc/park-backend.env
ExecStart=/opt/park/park-backend
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/park-backend

[Install]
WantedBy=multi-user.target
```

`/etc/park-backend.env` 里按[配置](#配置)一节写环境变量（例子里数据目录是 `/var/lib/park-backend`），权限设为只有 root 和服务用户可读。`park-backend healthcheck` 向本机的服务发一次就绪检查，退出码 0 表示就绪，可以用在监控脚本里。
