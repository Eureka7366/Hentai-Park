# 接口

[约定](#约定) · [路由总表](#路由总表) · [公开接口](#公开接口) · [播放入口](#播放入口) · [直连检查](#直连检查) · [管理接口](#管理接口) · [错误码](#错误码)

后台的全部接口。路由的唯一来源是 `src/http/mod.rs` 的 `route_table()`；新增或修改接口时，这份文档和 `tests/no_relay.rs` 里的路由清单一起改。示例里的站点和数据都是演示数据。

## 约定

**格式。** 请求和响应的正文都是 UTF-8 的 JSON，时间是 RFC 3339 的 UTC 时间。请求正文不超过 256 KiB。单个请求最长处理 180 秒，超时回 504。

**错误。** 状态码 400 及以上的响应，正文统一是：

```json
{"error": {"code": "not_found", "message": "没有这个内容"}}
```

`code` 是稳定的机器可读标识，见[错误码](#错误码)；`message` 是给人看的说明，不要用它做判断。

**访问方式。**

| 方式 | 怎么带 | 用在哪里 |
| --- | --- | --- |
| 公开 | 不需要任何凭据 | 推荐流、作品、播放入口、检查页本身 |
| 检查口令 | 查询参数 `token`，发起检查时给出，24 小时内有效 | 一次直连检查的样本和结果 |
| 管理口令 | 请求头 `Authorization: Bearer <口令>` | 管理接口和监控指标 |

没有配置管理口令时，管理接口一律回 404，和不存在一样；口令不对回 401。

**浏览器类别。** 同一个源在不同浏览器上的看法可能不同，所以面向用户的接口都要知道请求来自哪一类浏览器：查询参数 `client`，取值 `ios`、`android` 或 `desktop`。不带时按 User-Agent 推断。iPad 的“桌面版网站”模式会自称 Mac，前端应当明确带上 `client`。

**响应头。** 每个响应都带 `Referrer-Policy: no-referrer`、`X-Content-Type-Options: nosniff` 和 `Accept-Ranges: none`。除检查页和它的脚本样式是 `Cache-Control: no-cache` 外，其余都是 `no-store`。

**不发分段内容。** 带 `Range` 的请求得到的是完整的响应（200），不会有 206。

**出口类别。** 每条路由声明自己发哪一类内容，出口检查按类别限制内容类型和体积，见[不中转规则](NO_RELAY.md#二出口检查)。

## 路由总表

| 方法 | 路径 | 访问 | 出口类别 |
| --- | --- | --- | --- |
| GET | `/healthz` | 公开 | `json` |
| GET | `/readyz` | 公开 | `json` |
| GET | `/api/v1/feed` | 公开 | `json` |
| GET | `/api/v1/items/{id}` | 公开 | `json` |
| GET | `/media/play/{id}` | 公开 | `redirect` |
| POST | `/media/check/{id}` | 公开 | `json` |
| GET | `/probe` | 公开 | `page` |
| GET | `/probe/probe.js` | 公开 | `asset` |
| GET | `/probe/probe.css` | 公开 | `asset` |
| GET | `/probe/r/{run}/{sample}` | 检查口令 | `redirect` |
| GET | `/api/v1/probe/runs/{id}` | 检查口令 | `json` |
| POST | `/api/v1/probe/runs/{id}/results` | 检查口令 | `json` |
| POST | `/api/v1/probe/runs/{id}/network` | 检查口令 | `json` |
| GET | `/metrics` | 管理口令 | `text` |
| GET | `/api/v1/admin/egress` | 管理口令 | `json` |
| GET | `/api/v1/admin/summary` | 管理口令 | `json` |
| GET | `/api/v1/admin/sources` | 管理口令 | `json` |
| GET | `/api/v1/admin/sources/{key}` | 管理口令 | `json` |
| PATCH | `/api/v1/admin/sources/{key}` | 管理口令 | `json` |
| POST | `/api/v1/admin/sources/{key}/crawl` | 管理口令 | `json` |
| POST | `/api/v1/admin/sources/{key}/probe-runs` | 管理口令 | `json` |
| POST | `/api/v1/admin/sources/{key}/status` | 管理口令 | `json` |
| GET | `/api/v1/admin/probe-runs/{id}` | 管理口令 | `json` |
| POST | `/api/v1/admin/probe-runs/{id}/evaluate` | 管理口令 | `json` |

## 公开接口

### `GET /healthz`

进程活着就回 200。

```json
{"status": "ok", "version": "0.1.0"}
```

### `GET /readyz`

数据库连得上回 200 和 `{"status": "ready"}`，否则回 503（`not_ready`）。

### `GET /api/v1/feed`

推荐流的一页。第一期按收录时间倒序；个性化排序在第二期替换这里的顺序，接口形状不变。

| 参数 | 说明 |
| --- | --- |
| `client` | 浏览器类别，见[约定](#约定) |
| `category` | 只看一个分类：`gallery`、`illustration`、`doujin`、`anime`、`jav`、`adult`、`shortvideo`、`aiDrama`、`recording`、`asmr`、`novel`。其他值回 400 |
| `watchable` | `1` 表示只要能在站内看的（直接播或嵌入），不要“去源站看”的 |
| `limit` | 一页的条数，1 到 60，默认 30 |
| `cursor` | 上一页回应里的 `next_cursor`。不带就是第一页 |

```json
{
  "client": "desktop",
  "items": [
    {
      "id": 1,
      "kind": "video",
      "category": "adult",
      "source": "demo-video",
      "title": "演示视频一",
      "subtitle": "",
      "cover": {"url": "https://img.example.com/c/v1.jpg", "aspect": 1.78},
      "duration_seconds": 754,
      "language": "",
      "tags": ["演示", "高清"],
      "authors": ["演示作者"],
      "way": "direct",
      "confidence": "verified",
      "play": {"url": "/media/play/1", "report_url": "/media/check/1"}
    }
  ],
  "next_cursor": null
}
```

| 字段 | 说明 |
| --- | --- |
| `kind` | 作品类型：`video`、`voice`（音声）、`comic`（图集和漫画） |
| `category` | 源所属的分类，取值同上面的 `category` 参数 |
| `source` | 源的标识 |
| `cover.url` | 封面在源站的地址，浏览器直接加载。后台不代取封面 |
| `cover.aspect` | 封面的宽高比（宽 ÷ 高），源站没给时是 `null` |
| `duration_seconds` | 时长，没有时是 `null` |
| `tags`、`authors` | 源站给出的标签和作者，原文 |
| `way` | 这类浏览器上怎么看：`direct` 直接播、`embed` 嵌入源站播放器、`external` 只展示封面并去源站看 |
| `confidence` | 这个结论的可信度：`verified` 真机测过，`reachable` 只在自动化浏览器里测过，`none` 表示没有可以在站内看的办法（`external`） |
| `play` | 只在 `way` 是 `direct` 的视频和音声上出现。`url` 是[播放入口](#播放入口)，`report_url` 用来上报播放失败 |
| `next_cursor` | 下一页的位置；没有下一页时是 `null` |

一个作品出现在某一类浏览器的推荐流里，要同时满足：源已准入并在收录范围内；这类浏览器上封面测过能直连；正片测出了一种看法。没测过的浏览器类别什么也看不到。

第一期的边界：小说会被收录进目录，但不出现在推荐流里；图集和漫画只有封面这一格，翻页接口在第二期；`external` 的作品暂时不带源站作品页的链接。

### `GET /api/v1/items/{id}`

单个作品，字段与推荐流里的一格相同。参数只有 `client`。这类浏览器看不到的作品回 404，不区分原因。

`way` 是 `embed` 时多一个字段：

```json
{"embed": {"url": "https://www.example.net/embed/e1"}}
```

`url` 由管理员为这个源填写的嵌入页模板生成；没有模板的源是 `null`（靠插件现取嵌入页属于第二期）。

## 播放入口

### `GET /media/play/{id}`

把播放器带到源站的播放地址。成功时回 302，`Location` 是源站地址，**没有正文**。之后的每一个字节都在浏览器和源站之间。

播放器直接把这个地址当作媒体地址使用：

```html
<video src="/media/play/1?client=desktop" controls></video>
```

| 参数 | 说明 |
| --- | --- |
| `client` | 浏览器类别 |
| `episode` | 分集的编号。不带时是第一集 |
| `q` | 清晰度上限，例如 `720`：取不高于它的最高一档，没有就取最低一档。不带时用源站的首选线路 |

只有“源已准入、这类浏览器测过可以直连”的视频和音声能得到跳转。

| 状态 | 错误码 | 含义 |
| --- | --- | --- |
| 404 | `not_found` | 没有这个作品，或者这类浏览器看不到它 |
| 409 | `not_direct` | 这类浏览器上这个源不能直接播（看法是嵌入或去源站看） |
| 502 | `no_direct_line` | 源站这次没有给出可以直连的地址 |
| 502 | `upstream_failed` | 向源站取地址失败 |

播放地址取到后存进所有人共用的缓存，默认 10 分钟；地址自带过期时间时以更早的为准。同一个作品同时只向源站取一次。跳转的目标可能是普通文件，也可能是 HLS 清单；第一期的接口不预先告知是哪一种。

### `POST /media/check/{id}`

播放器上报“这条地址播不了”。参数与播放入口相同，没有正文。后台作废缓存并向源站重新取一次；地址取到后的 30 秒内不会重取，所以反复上报不会被拿来刷源站。

| 回应 | 含义 |
| --- | --- |
| `{"status": "refreshed", "lines": 2}` | 已经重新取到地址，播放器可以重新请求播放入口 |
| `{"status": "too_soon"}` | 地址是刚取的，没有重取。稍后再试 |
| `{"status": "unavailable"}` | 源站这次没有给出可以直连的地址 |

## 直连检查

新源准入前的检查，流程见[新源准入手册](ADMISSION.md)。这一组接口由检查页和自动运行器使用。

### `GET /probe`

检查页。页面本身是固定的，不含任何检查数据；它凭链接里的 `run` 和 `token` 去取样本。链接由发起检查的接口给出。

| 参数 | 说明 |
| --- | --- |
| `run`、`token` | 检查的编号和口令 |
| `client` | 覆盖自动识别的浏览器类别 |
| `auto` | `1` 表示打开后自动开始，自动运行器使用 |
| `emulated` | `1` 表示这是自动化浏览器。自动化浏览器即使不带也会被识别出来 |

`/probe/probe.js` 和 `/probe/probe.css` 是它的脚本和样式。

### `GET /api/v1/probe/runs/{id}`

一次检查的样本清单。

```json
{
  "id": "0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11",
  "source": {"key": "demo-video", "name": "演示视频站", "kind": "video", "category": "adult"},
  "note": "第一次准入检查",
  "created_at": "2026-01-10T08:00:00Z",
  "expires_at": "2026-01-11T08:00:00Z",
  "samples": [
    {
      "id": 1, "item_id": 1, "kind": "cover", "format": "",
      "url": "https://img.example.com/c/v1.jpg",
      "entry_path": null,
      "detail": {"declared_headers": []}
    },
    {
      "id": 2, "item_id": 1, "kind": "page", "format": "",
      "url": "https://www.example.com/watch/v1",
      "entry_path": null,
      "detail": {}
    },
    {
      "id": 3, "item_id": 1, "kind": "video", "format": "file",
      "url": "https://cdn.example.com/v/v1-720.mp4",
      "entry_path": "/probe/r/0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11/3",
      "detail": {"label": "720P", "quality": 720, "episode": "_", "origin": "videos", "declared_headers": []}
    }
  ]
}
```

| 字段 | 说明 |
| --- | --- |
| `kind` | `cover` 封面、`video`、`audio`、`image` 图片、`embed` 嵌入页、`page` 源站作品页（只记录，不检查） |
| `format` | 视频和音频的封装形式：`file` 或 `hls` |
| `url` | 样本在源站的地址，由设备的浏览器直接去取 |
| `entry_path` | 视频和音频样本的检查用跳转入口：正式播放是经跳转入口交给播放器的，检查时照样走一遍 |
| `detail` | 取样时的附带信息。`declared_headers` 是插件声明这个地址需要的请求头的名字；HLS 样本带有后台读清单时看到的分片、密钥和初始化段的地址 |

口令不对或没有这次检查回 404；检查超过 24 小时回 410（`expired`）。

### `GET /probe/r/{run}/{sample}`

检查用的跳转入口。和正式的播放入口一样，只回一条指向样本地址的 302，没有正文。

### `POST /api/v1/probe/runs/{id}/results`

一台设备交回它看到的现象。结论由后台按证据判定（规则在 `src/probe/classify.rs`），设备不能自己报结论。

```json
{
  "session": "5f0c2a9e7b6d4c1a8e3f2b1d",
  "client_class": "android",
  "results": [
    {"sample_id": 1, "evidence": {"element": {"event": "loaded", "width": 320, "height": 180}}},
    {"sample_id": 3, "evidence": {
      "codec": {"supported": true},
      "element": {"event": "playing", "current_time": 0.4},
      "entry": {"event": "playing", "current_time": 0.4}
    }}
  ]
}
```

| 字段 | 说明 |
| --- | --- |
| `session` | 这台设备这次访问的标识，8 到 64 个字母、数字、`_` 或 `-`。同一个 `session` 对同一个样本重复提交时，后一次覆盖前一次 |
| `client_class` | `ios`、`android` 或 `desktop` |
| `emulated` | 是否来自自动化浏览器，默认 `false`。`ios` 不接受 `true`：iPhone 和 iPad 只认真机 |
| `results` | 1 到 64 条。`evidence` 是一个对象，不超过 16 KiB |

证据里用到的字段：

| 字段 | 含义 |
| --- | --- |
| `element.event` | 图片或播放元素的结果：`loaded`、`playing`、`loadedmetadata`、`error`、`timeout`、`unsupported` |
| `codec.supported` | 这个浏览器有没有对应的解码器 |
| `fetch.ok` | 脚本能否跨域直接取到这个地址 |
| `hls` | HLS 样本：`native`（浏览器自带的播放，形状同 `element`）、`mse`（是否支持媒体源扩展），以及 `playlist`、`segment`、`key`、`init` 各自能否跨域取到；`peek_segment`、`peek_key`、`peek_init` 是后台读清单时看到的那几个地址能否取到 |
| `entry` | 经跳转入口再试一次的结果，形状同 `element` |
| `manual` | 嵌入页由人确认的结果：`yes` 或 `no` |
| `network` | 自动运行器在网络层看到的情况，由下一个接口补交 |

回应里是后台判定的结论：

```json
{"outcomes": [{"sample_id": 1, "outcome": "played"}, {"sample_id": 3, "outcome": "played"}]}
```

`outcome` 的取值：`played` 真的播放或显示出来了，`reachable` 地址可达但没有播放的证据，`failed` 不通，`unsupported` 这个浏览器无法判断，`skipped` 没有证据。

### `POST /api/v1/probe/runs/{id}/network`

自动运行器补交它在网络层看到的情况，合并进同一个 `session` 已有的结果并重新判定。这个接口交来的结果一律算作来自自动化浏览器。

```json
{
  "session": "5f0c2a9e7b6d4c1a8e3f2b1d",
  "client_class": "desktop",
  "observations": [
    {"sample_id": 3, "network": {"status": 206, "referer_sent": false}}
  ]
}
```

`network` 里用到的字段：`status` 状态码，`referer_sent` 请求有没有带来路，`frame_blocked` 嵌入页的响应头是否禁止被嵌入，以及 `peek_segment`、`peek_key`、`peek_init` 各自的 `status`。回应同上一个接口。

## 管理接口

全部需要管理口令。

### `GET /metrics`

Prometheus 文本格式的监控指标。

| 指标 | 含义 |
| --- | --- |
| `park_backend_egress_responses_total{class}` | 各出口类别发出的响应数。`class="redirect"` 是发出的跳转次数，`error` 是错误响应，`empty` 是其他没有正文的响应 |
| `park_backend_egress_bytes_total{class}` | 各出口类别发出的正文字节数。`redirect` 永远是 0 |
| `park_backend_egress_violations_total{reason}` | 被出口检查拦下的响应数，任何非零值都应告警 |
| `park_backend_build_info{version}` | 后台的版本 |

### `GET /api/v1/admin/egress`

出口计数，用来和服务器网卡的出站流量对账。计数从进程启动时算起。

```json
{
  "classes": {
    "asset": {"responses": 2, "bytes": 29934},
    "empty": {"responses": 0, "bytes": 0},
    "error": {"responses": 2, "bytes": 140},
    "json": {"responses": 22, "bytes": 16860},
    "page": {"responses": 1, "bytes": 2742},
    "redirect": {"responses": 3, "bytes": 0},
    "text": {"responses": 0, "bytes": 0},
    "thumbnail": {"responses": 0, "bytes": 0}
  },
  "bytes_total": 49676,
  "violations": {"video": 0, "audio": 0, "playlist": 0, "binary": 0, "content_type": 0,
                 "missing_content_type": 0, "declared_size": 0, "streamed_size": 0,
                 "media_signature": 0, "range": 0, "upgrade": 0, "method": 0},
  "violations_total": 0,
  "recent_violations": []
}
```

`recent_violations` 是最近 32 次拦截，每条有时间 `at`、原因 `reason`、请求的 `method` 和 `path`（不含查询串）、路由的出口类别 `class` 和细节 `detail`。

### `GET /api/v1/admin/summary`

总览。

```json
{
  "sources": {
    "present": 102, "removed": 0,
    "by_status": {"admitted": 12, "pending": 90},
    "by_eligibility": {"ok": 61, "category_later": 23, "metadata_only": 9, "category_excluded": 8, "account_required": 1},
    "tested": 14, "retest_needed": 1
  },
  "ways": {
    "ios": {"body": {"direct": 5, "embed": 3, "external": 2, "hidden": 1}, "playlist_only": 2, "cover_direct": 10, "cover_blocked": 1},
    "android": {"body": {"direct": 7, "embed": 3, "external": 2, "hidden": 1}, "playlist_only": 2, "cover_direct": 12, "cover_blocked": 1},
    "desktop": {"body": {"direct": 8, "embed": 3, "external": 2, "hidden": 1}, "playlist_only": 1, "cover_direct": 13, "cover_blocked": 1}
  },
  "items": {"total": 4210, "sources_with_items": 14},
  "egress": {"bytes_total": 49676, "violations_total": 0}
}
```

| 字段 | 说明 |
| --- | --- |
| `sources.present`、`removed` | 插件包里现有的源数，和已经被移出插件包的源数。后面几项只统计现有的源 |
| `sources.tested` | 有按当前插件版本测出的能力表的源数 |
| `sources.retest_needed` | 插件更新后还没有重新检查的源数 |
| `ways.<类别>.body` | 这类浏览器上，正片落在每种看法上的源数 |
| `ways.<类别>.playlist_only` | 其中“只差播放清单”的源数：清单要来路而分片开放 |
| `ways.<类别>.cover_direct`、`cover_blocked` | 封面能直连和不能直连的源数 |

### `GET /api/v1/admin/sources`

全部源，按分类和标识排序：`{"sources": [...]}`。每一项是下面“一个源”的字段，其中能力表是精简形式（没有 `run_id`、`evidence` 和 `tested_at`），也没有 `last_probe_run` 和 `play_stats_7d`。

### `GET /api/v1/admin/sources/{key}`

一个源的全部情况。

```json
{
  "key": "demo-video",
  "name": "演示视频站",
  "kind": "video",
  "category": "adult",
  "version": "0.0.1",
  "script_sha256": "7c884df5ed063c639c81c45b532ca3daa8c209effa6e189cfbd5785f61d11e22",
  "present": true,
  "eligibility": "ok",
  "eligible": true,
  "status": "admitted",
  "status_reason": "",
  "tested_sha256": "7c884df5ed063c639c81c45b532ca3daa8c209effa6e189cfbd5785f61d11e22",
  "retest_needed": false,
  "admitted_at": "2026-01-10T08:30:00Z",
  "crawl_enabled": true,
  "embed_template": null,
  "created_at": "2026-01-09T02:00:00Z",
  "updated_at": "2026-01-10T08:30:00Z",
  "items": 128,
  "capabilities": [
    {
      "source_key": "demo-video", "part": "video", "client_class": "desktop",
      "way": "direct", "confidence": "verified", "playlist_only": false,
      "tested": 3, "passed": 3,
      "run_id": "0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11",
      "evidence": {
        "direct": {"played": 3, "reachable": 0, "failed": 0, "unsupported": 0, "emulated_only": false},
        "embed": {"played": 0, "reachable": 0, "failed": 0, "unsupported": 0, "emulated_only": true},
        "page_samples": 3, "hls_observations": 0, "hls_playlist_only": 0
      },
      "tested_at": "2026-01-10T08:20:00Z"
    }
  ],
  "last_crawl": {
    "source_key": "demo-video", "feed_key": "latest", "page": 1, "status": "ok",
    "seen": 24, "added": 3, "filtered": 0, "error_code": "", "error_message": "",
    "finished_at": "2026-01-10T09:00:00Z"
  },
  "last_probe_run": {
    "id": "0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11", "source_key": "demo-video",
    "script_sha256": "7c884df5ed063c639c81c45b532ca3daa8c209effa6e189cfbd5785f61d11e22",
    "note": "第一次准入检查", "created_at": "2026-01-10T08:00:00Z"
  },
  "play_stats_7d": [
    {"source_key": "demo-video", "client_class": "desktop", "redirects": 412, "failures": 3, "resolve_errors": 0}
  ]
}
```

| 字段 | 说明 |
| --- | --- |
| `kind`、`category`、`version` | 取自插件清单 |
| `script_sha256` | 当前插件内容的摘要 |
| `present` | 插件是否还在插件包里 |
| `eligibility`、`eligible` | 收录范围的判断，取值见[准入手册](ADMISSION.md#几个词)。`eligible` 为真才能抓取、检查和准入 |
| `status`、`status_reason` | 准入状态：`pending`、`admitted`、`suspended`、`rejected`，以及停用或拒绝的原因 |
| `tested_sha256`、`retest_needed` | 能力表是按哪个插件版本测的。与 `script_sha256` 不同时 `retest_needed` 为真 |
| `crawl_enabled` | 是否参与定时抓取 |
| `embed_template` | 嵌入页的地址模板 |
| `items` | 目录里这个源的作品数 |
| `capabilities` | 能力表：每个内容部分（`part`）在每类浏览器（`client_class`）上的看法。`tested` 和 `passed` 是得出结论的那一类样本的观察数和通过数，`run_id` 是写入这一行的检查 |
| `last_crawl`、`last_probe_run` | 最近一次抓取和最近一次检查，没有时是 `null` |
| `play_stats_7d` | 最近 7 天每类浏览器的跳转次数、播放器上报的失败次数和取地址失败次数 |

### `PATCH /api/v1/admin/sources/{key}`

修改一个源的设置。两个字段都可以省略；出现不认识的字段回 400。回应是修改后的源（不含能力表等附加字段）。

```json
{"crawl_enabled": true, "embed_template": "https://www.example.net/embed/{id}"}
```

| 字段 | 说明 |
| --- | --- |
| `crawl_enabled` | 是否参与定时抓取。不在收录范围内的源不能打开（409，`not_eligible`） |
| `embed_template` | 源站官方嵌入播放页的地址模板：HTTPS 地址，含 `{id}`，后者会被换成作品在源站的编号。`null` 或空字符串表示清除 |

### `POST /api/v1/admin/sources/{key}/crawl`

立即抓取这个源的前几页列表。正文可以省略。

```json
{"pages": 1}
```

`pages` 是 1 到 3，默认 1。回应：

```json
{"feed": "latest", "pages": 1, "seen": 24, "added": 3, "filtered": 0, "skipped": 0}
```

`seen` 是列表里读到的条数，`added` 是其中新入库的，`filtered` 是被内容底线丢弃的，`skipped` 是类型不收或字段不全而跳过的。

错误：404；409 `not_eligible`（不在收录范围内）或 `no_feed`（没有可用的列表入口）；502 `upstream_failed`（插件调用失败）。

### `POST /api/v1/admin/sources/{key}/probe-runs`

发起一次直连检查。后台从这个源最近收录的作品里取样：封面地址、正片地址、嵌入页和作品页。正文可以省略。

```json
{"items": 3, "note": "第一次准入检查"}
```

`items` 是取几个作品作样本，1 到 5，默认 3。`note` 会显示在检查页上，最多 200 个字符。回应：

```json
{
  "id": "0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11",
  "token": "c04b9c1f6720f89a211ac02fb269b6e6aa8aceb289b20ba5",
  "samples": 9,
  "notes": [],
  "page_path": "/probe?run=0b8f6f0e-3d0c-4c59-9a39-5b1f3a1f7d11&token=c04b9c1f6720f89a211ac02fb269b6e6aa8aceb289b20ba5"
}
```

口令只在这里给出一次，数据库里只存它的摘要。`notes` 列出取样时没取到的东西和原因。

错误：404；409 `not_eligible` 或 `no_items`（目录里还没有这个源的作品，先抓取一次）；502 `no_samples`（没有取到任何可检查的样本）或 `upstream_failed`。

### `GET /api/v1/admin/probe-runs/{id}`

一次检查的全部情况：

| 字段 | 说明 |
| --- | --- |
| `run` | 检查本身：`id`、`source_key`、`script_sha256`、`note`、`created_at` |
| `samples` | 样本，字段同[样本清单](#get-apiv1proberunsid)，另有 `run_id` 和取样时间 `resolved_at`，没有 `entry_path` |
| `results` | 各设备交回的结果：`sample_id`、`client_class`、`session`、`emulated`、后台判定的 `outcome`、原始的 `evidence`、设备的 `user_agent`，以及 `created_at` 和 `updated_at` |
| `preview` | 按目前的结果会得出的能力表，形状同下一个接口的 `capabilities` |

### `POST /api/v1/admin/probe-runs/{id}/evaluate`

把一次检查的结论写成这个源的能力表。不改变准入状态，没有正文。

```json
{
  "capabilities": [
    {
      "part": "cover", "client_class": "ios", "way": "direct", "confidence": "verified",
      "playlist_only": false, "tested": 3, "passed": 3,
      "evidence": {"played": 3, "reachable": 0, "failed": 0, "unsupported": 0, "emulated_only": false}
    },
    {
      "part": "video", "client_class": "ios", "way": "direct", "confidence": "verified",
      "playlist_only": false, "tested": 3, "passed": 3,
      "evidence": {
        "direct": {"played": 3, "reachable": 0, "failed": 0, "unsupported": 0, "emulated_only": false},
        "embed": {"played": 0, "reachable": 0, "failed": 0, "unsupported": 0, "emulated_only": true},
        "page_samples": 3, "hls_observations": 0, "hls_playlist_only": 0
      }
    }
  ],
  "kept_classes": ["desktop"]
}
```

写入按浏览器类别进行：`capabilities` 是这次检查得出了结论的类别，它们的旧记录被整体替换；`kept_classes` 是这次没有测、沿用旧结论的类别。旧结论只有在它也是按当前的插件版本测出来时才会沿用，否则一并清除。

错误：404；409 `stale`（插件在这次检查之后更新了）或 `no_results`（还没有任何设备交回能下结论的结果）。

### `POST /api/v1/admin/sources/{key}/status`

修改准入状态。回应是修改后的源。

```json
{"status": "suspended", "reason": "源站改版，等插件更新"}
```

`status` 是 `pending`、`admitted`、`suspended` 或 `rejected`。`reason` 最多 200 个字符，准入时不使用。

准入有三个条件，不满足时回 409：

| 错误码 | 含义 |
| --- | --- |
| `not_eligible` | 不在收录范围内 |
| `not_evaluated` | 没有按当前插件版本测出的能力表 |
| `nothing_watchable` | 能力表里没有任何一类浏览器能看正片 |

## 错误码

| 状态 | 错误码 | 含义 |
| --- | --- | --- |
| 400 | `bad_request` | 参数或正文不合规 |
| 401 | `unauthorized` | 管理口令不对 |
| 404 | `not_found` | 不存在，或者对当前请求不可见。管理口令未配置时管理接口也回它 |
| 409 | `not_direct` | 这类浏览器上不能直接播放 |
| 409 | `not_eligible` | 源不在收录范围内 |
| 409 | `no_feed` | 源没有可用的列表入口 |
| 409 | `no_items` | 目录里还没有这个源的作品 |
| 409 | `stale` | 插件在检查之后更新了 |
| 409 | `no_results` | 检查还没有能下结论的结果 |
| 409 | `not_evaluated` | 没有按当前插件版本测出的能力表 |
| 409 | `nothing_watchable` | 没有任何一类浏览器能看这个源的正片 |
| 410 | `expired` | 检查链接已经过期 |
| 413 | `too_large` | 请求正文太大 |
| 500 | `internal` | 后台出错 |
| 500 | `egress_blocked` | 响应被出口检查拦下。出现它说明后台有缺陷，应当告警 |
| 502 | `no_direct_line` | 源站这次没有给出可以直连的播放地址 |
| 502 | `no_samples` | 取样时没有取到任何可检查的样本 |
| 502 | `upstream_failed` | 调用插件或访问源站失败 |
| 503 | `not_ready` | 数据库暂时不可用 |
| 504 | 无正文 | 请求处理超时 |
