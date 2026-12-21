# 接口

[约定](#约定) · [路由总表](#路由总表) · [公开接口](#公开接口) · [推荐与目录](#推荐与目录) · [打开作品](#打开作品) · [前端页面](#前端页面) · [播放入口](#播放入口) · [直连检查](#直连检查) · [管理接口](#管理接口) · [错误码](#错误码)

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
| 公开 | 不需要任何凭据 | 前端页面、推荐、搜索、作品、播放入口、检查页本身 |
| 检查口令 | 查询参数 `token`，发起检查时给出，24 小时内有效 | 一次直连检查的样本和结果 |
| 管理口令 | 请求头 `Authorization: Bearer <口令>` | 管理接口和监控指标 |

没有配置管理口令时，管理接口一律回 404，和不存在一样；口令不对回 401。

**浏览器类别。** 同一个源在不同浏览器上的看法可能不同，所以面向用户的接口都要知道请求来自哪一类浏览器：查询参数 `client`，取值 `ios`、`android` 或 `desktop`。不带时按 User-Agent 推断。iPad 的“桌面版网站”模式会自称 Mac，前端应当明确带上 `client`。

**响应头。** 每个响应都带 `Referrer-Policy: no-referrer`、`X-Content-Type-Options: nosniff` 和 `Accept-Ranges: none`。检查页、前端页面和它们的脚本样式可以缓存（文件名带内容摘要的是长期缓存，其余是 `no-cache`），接口一律是 `no-store`。

**不发分段内容。** 带 `Range` 的请求得到的是完整的响应（200），不会有 206。

**出口类别。** 每条路由声明自己发哪一类内容，出口检查按类别限制内容类型和体积，见[不中转规则](NO_RELAY.md#二出口检查)。

## 路由总表

| 方法 | 路径 | 访问 | 出口类别 |
| --- | --- | --- | --- |
| GET | `/` | 公开 | `page` |
| GET | `/assets/{file}` | 公开 | `asset` |
| GET | `/manifest.webmanifest` | 公开 | `asset` |
| GET | `/icon.svg` | 公开 | `asset` |
| GET | `/healthz` | 公开 | `json` |
| GET | `/readyz` | 公开 | `json` |
| GET | `/api/v1/feed` | 公开 | `json` |
| GET | `/api/v1/items/{id}` | 公开 | `json` |
| GET | `/api/v1/items/{id}/open` | 公开 | `json` |
| GET | `/api/v1/items/{id}/pages` | 公开 | `json` |
| GET | `/api/v1/items/{id}/text` | 公开 | `json` |
| GET | `/api/v1/items/{id}/segments` | 公开 | `json` |
| GET | `/thumb/{id}` | 公开 | `thumbnail` |
| POST | `/api/v1/items/lookup` | 公开 | `json` |
| POST | `/api/v1/recommend` | 公开 | `json` |
| GET | `/api/v1/search` | 公开 | `json` |
| GET | `/api/v1/catalog` | 公开 | `json` |
| POST | `/api/v1/events` | 公开 | `json` |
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

按收录时间倒序的一页，不做个性化。前端用的是 [`POST /api/v1/recommend`](#post-apiv1recommend)；这个接口留给排查和脚本。

| 参数 | 说明 |
| --- | --- |
| `client` | 浏览器类别，见[约定](#约定) |
| `category` | 只看一个分类：`gallery`、`illustration`、`doujin`、`anime`、`jav`、`adult`、`shortvideo`、`aiDrama`、`recording`、`asmr`、`novel`、`feed`。其他值回 400 |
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
      "tags": ["巨乳", "高清"],
      "source_tags": ["big tits", "HD"],
      "authors": ["演示作者"],
      "orientation": "landscape",
      "region": "",
      "skin": "",
      "hot_rank": 3,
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
| `page_count` | 图集优先使用源站提供的作品张数，缺失时使用首话张数。未知时为 `null`，与临时图片地址分开保存 |
| `title_tags` | 从标题识别的补充兴趣词，已去掉与 `tags` 重复的词，用于本机兴趣学习 |
| `tags` | 归一后的标签，推荐和搜索用的是它，见[推荐](RECOMMEND.md#标签从哪来) |
| `source_tags`、`authors` | 源站给出的标签和作者，原文 |
| `orientation` | 画面方向：`portrait`、`landscape`、`square`，不知道时是空串 |
| `region`、`skin` | 地区（`jp`、`cn`、`kr`、`sea`、`western`、`latin`、`other`）和肤色（`fair`、`tan`、`dark`），判断不出时是空串 |
| `hot_rank` | 在源站热门榜上的名次（从 1 起），不在榜上是 `null` |
| `way` | 这类浏览器上怎么看：`direct` 直接播、`embed` 嵌入源站播放器、`external` 提供源站入口。`can_try` 为真时还可手动尝试嵌入 |
| `confidence` | 这个结论的可信度：`verified` 真机测过，`reachable` 只在自动化浏览器里测过，`none` 表示没有可以在站内看的办法（`external`） |
| `play` | 只在 `way` 是 `direct` 的视频和音声上出现。`url` 是[播放入口](#播放入口)，`report_url` 用来上报播放失败 |
| `next_cursor` | 下一页的位置；没有下一页时是 `null` |

一个作品出现在某一类浏览器的推荐流里，要同时满足：源已准入并在收录范围内；这类浏览器上封面测过能直连；正片测出了一种看法。没测过的浏览器类别什么也看不到。

小说会被收录进目录，但目前不出现在任何列表里：正文是文字，只能经后台发给浏览器，这件事还没有定。

### `GET /api/v1/items/{id}`

单个作品，字段与推荐流里的一格相同。参数只有 `client`。这类浏览器看不到的作品回 404，不区分原因。

`way` 是 `embed` 时多一个字段：

```json
{"embed": {"url": "https://www.example.net/embed/e1", "mode": "strict"}}
```

`url` 由管理员为这个源填写的嵌入页模板生成；没有模板的源是 `null`。要现取嵌入页和作品页链接，用 [`GET /api/v1/items/{id}/open`](#get-apiv1itemsidopen)。

## 推荐与目录

### `POST /api/v1/recommend`

按画像排一屏。算法见[推荐](RECOMMEND.md)。服务器不保存请求里的画像。

```json
{
  "client": "desktop",
  "mode": "grid",
  "category": null,
  "limit": 30,
  "seen": [12, 15],
  "exclude_categories": ["novel"],
  "watchable": false,
  "profile": {
    "strength": "standard",
    "categories": {"adult": {"a": 6, "b": 3.2, "f": 0.4, "n": 41}},
    "regions": {"jp": {"a": 4, "b": 1, "f": 0, "n": 18}},
    "skins": {"tan": {"a": 3, "b": 0.5, "f": 0, "n": 9}},
    "kinds": {"video": 1.5},
    "tags": {"人妻": 2.4, "户外": -1},
    "orientation": ""
  }
}
```

| 字段 | 说明 |
| --- | --- |
| `client` | 浏览器类别，见[约定](#约定) |
| `mode` | `grid`（默认）或 `swipe`。`swipe` 返回能直接播放、阅读或已通过嵌入验证的作品 |
| `category` | 支持具体分类或按形态筛选（`video` 视频、`comic` 图片、`voice` 音频、`novel` 小说、`feed` 吃瓜图文），`null` 或不带是全部 |
| `limit` | 条数，1 到 60 |
| `seen` | 这次会话已经展示过的作品编号，最多 600 个，不会再给 |
| `exclude_categories` | 用户关掉的分类 |
| `watchable` | `true` 时不要“去源站看”的 |
| `profile.strength` | 推荐强度：`conservative`、`standard`、`bold` |
| `profile.categories`、`profile.regions` | 每个分类、地区的计数：`a` 喜欢，`b` 略过，`f` 近期看腻值，`n` 展示次数 |
| `profile.kinds` | 各种形态的看腻值 |
| `profile.tags` | 标签权重，最多 64 个，多了只留绝对值大的 |
| `profile.orientation` | 偏好的画面方向：`portrait`、`landscape` 或空串 |

画像里的数都会被收进合理范围，非数和过大的值不起作用；一个不带 `profile` 的请求按新用户处理。

回应的 `items` 与推荐流的一格字段相同，另有 `why`：`interest`（按兴趣）、`hot`（热门）、`explore`（探索）、`probe`（试水）。`explain` 说明这一屏是怎么组成的：

```json
{
  "client": "desktop",
  "items": [{"id": 31, "why": "hot"}],
  "explain": {"maturity": 0.3, "main": "adult", "marginal": ["anime"], "interest": 12, "hot": 14, "explore": 3, "probe": 1}
}
```

没有下一页的概念：再要一屏时把已经拿到的编号放进 `seen`。`items` 为空表示没有新的可给了。

### `GET /api/v1/search`

匹配标题、副标题、作者、原始标签或归一标签。可选的 `category` 与推荐接口相同。参数：`q`（1 到 64 个字符）、`client`、`limit`（1 到 60，默认 30）、`offset`（0 到 600）。按作品形态交错分页，每种形态内优先显示标签命中项，其次按热门榜名次和站内打开次数。搜索词会先按别名表归一，所以搜源站的原文标签也能找到。

```json
{"client": "desktop", "items": [], "next_offset": null}
```

`next_offset` 是下一页的起点，没有更多时是 `null`。

### `GET /api/v1/catalog`

这类浏览器上现在有内容的分类，以及最常见的 60 个标签。`suggestions` 为搜索页提供每个分类最多 40 个提示词，取自每类最近 500 条可见作品的标签及标题别名。`all` 优先显示多种形态都有结果的词，`video`、`comic`、`voice` 和具体分类只展示本类命中的词。参数只有 `client`。结果在进程里缓存一小段时间。

```json
{"client": "desktop", "categories": [{"key": "adult", "count": 420}], "tags": [{"tag": "人妻", "count": 57}]}
```

### `POST /api/v1/items/lookup`

按编号取一批卡片，给收藏和历史用。请求 `{"client": "desktop", "ids": [3, 9]}`，最多 200 个编号。已经看不到的作品（下架、源被停用、这类浏览器看不了）不在结果里，调用方按自己的顺序排列。

### `POST /api/v1/events`

匿名地记一批打开和喜欢，只用来算站内热度。请求 `{"opens": [3], "likes": [9], "unlikes": []}`，每组最多 64 个编号。不带任何用户标识，也不记是谁发的；前端在无痕浏览时不调用它。

## 打开作品

### `GET /api/v1/items/{id}/open`

卡片有已保存的作品页时提供 `source_url`。打开音视频详情后，`alternatives` 列出首选线路之外的跳转入口、格式和清晰度。`frames` 提供可供选择的沙箱页面，只有 `watch.way` 为 `embed` 时才默认嵌入。页面地址存在不代表已起播。

打开一条作品：卡片上的字段，加上简介、分集、源站作品页的链接，以及这类浏览器上怎么看。参数：`client`，`episode`（分集编号，不带是第一集）。

吃瓜文章使用 `kind: "article"` 和 `category: "feed"`，经过同一套源准入、推荐和搜索流程。详情沿用 `watch.way: "direct"`，正文的 `watch.blocks` 按源站顺序排列。文字块使用 `text`，图片块使用 `url`，视频块使用 `play_url`、`report_url` 并可带 `preview`。视频使用正文中的稳定分段编号，浏览器跟随跳转直连源站。文章过长时 `watch.truncated` 为真。正文会经过内容规则检查，不存入普通详情缓存。

外部作品第一次打开时后台向源站取一次详情并存下，之后大家共用。

```json
{
  "id": 1,
  "title": "演示视频一",
  "description": "一段简介",
  "episodes": [{"id": "e1", "title": "上"}, {"id": "e2", "title": "下"}],
  "source_url": "https://www.example.com/v/1",
  "watch": {"way": "direct", "play_url": "/media/play/1?episode=e1", "report_url": "/media/check/1?episode=e1", "format": "hls", "qualities": [720, 480]}
}
```

`watch` 有六种形状：


| 形状 | 含义 |
| --- | --- |
| `{"way": "direct", "play_url", "report_url", "format", "qualities"}` | 视频或音声，能直接播。把 `play_url` 交给播放元素；`format` 是 `file`、`hls` 或 `null`（不知道）。`play_url` 形如 `/api/v1/items/{id}/segments` 时不是媒体地址，而是分片地址表，见下 |
| `{"way": "direct", "pages_url"}` | 图集或漫画，图片能直连。向 `pages_url` 取图片地址 |
| `{"way": "direct", "text_url"}` | 小说。向 `text_url` 取正文；`episodes` 是章节目录 |
| `{"way": "direct", "error"}` | 本应能直接播，但这次没取到地址。`error` 是给人看的原因 |
| `{"way": "embed", "url"}` | 嵌入源站自己的播放器。`url` 来自源的嵌入页模板，没有模板时向插件现取。回应顶层另有 `frame_mode`（`strict` 或 `relaxed`），决定嵌入框的沙箱档位 |
| `{"way": "external", "url"}` | 只能去源站看。`url` 是作品页，取不到时是 `null` |

### `GET /api/v1/items/{id}/pages`

只需图集张数时传 `count_only=true`，不指定 `chapter`。返回 `{"page_count":8}`，优先读数据库，未知时查询详情或首话清单，不逐页解析令牌。

漫画一话的图片地址。参数：`client`，`chapter`（不带是第一话）。只回地址，图片由浏览器直接向源站取，取的时候不带来路。

```json
{"chapter": "ch1", "pages": [{"url": "https://img.example.org/p/c1-001.jpg", "width": 1200, "height": 1700}]}
```

图片需要先在源站一侧还原（打乱过的切片）才能看的作品，回 409 `not_displayable`：还原要读到图片内容，那就得经过后台，所以不做。需要逐张换取地址的源，一话最多换 40 张。

### `GET /api/v1/items/{id}/text`

小说一章的正文。参数：`client`，`chapter`（章节编号，不带是第一章）。正文由后台向源站取来并存下（三十天），之后大家共用。

```json
{"chapter": "c1", "title": "第一章", "paragraphs": ["第一段。", "第二段。"], "truncated": false}
```

`paragraphs` 是一段一段的纯文字，不含标记，前端按文字显示。一章超过 600 KiB 时只留前面的部分，`truncated` 为 `true`。

错误：404（不是小说、看不到，或者这一章不能显示）；502 `no_text`（源站这次没给出正文）或 `upstream_failed`。

### `GET /thumb/{id}`

后台存的封面小图：JPEG，宽不超过 360 像素，不超过 120 KiB。没有参数；地址以作品卡片里的 `cover.url` 为准（带一个版本号，封面换了地址跟着变），回应带长期缓存。没有小图时是 404。

卡片的 `cover.url` 有三种取值：源站的封面地址（这类浏览器能直连）；`/thumb/{id}?v=…`（取不到原封面而后台存了小图，或者后台设成了所有封面都存）；空字符串（没有封面的小说，前端显示文字封面；没有封面但能直接播的视频，前端用 `play.url` 取正片开头几秒当封面）。

## 前端页面

### `GET /`、`GET /assets/{file}`、`GET /manifest.webmanifest`、`GET /icon.svg`

前端界面（`web/` 的构建产物）。只有配置了 `PARK_BACKEND_WEB_DIR` 才有，否则都是 404。文件在启动时读进内存：`index.html`、根目录下的图标和清单、`assets/` 下的脚本、样式和字体。目录里别的文件（图片、视频等）不会被装载，也就发不出去。

首页带页面安全策略：脚本和样式只能来自本站，不允许内联；图片、视频、嵌入页放开到 `https:`，因为它们本来就是浏览器直接向源站取的。页面是固定的，不含任何用户数据。

### `GET /api/v1/items/{id}/segments`

只对打开了“拼清单”的源里、判为直接播的视频和音声有效，其余回 404。参数：`client`，`episode`。回一份分片地址表，浏览器据此在本地拼出播放清单；后台不发清单原文，也不取分片。

```json
{
  "target": 6, "sequence": 0,
  "prefix": "https://cdn.example.com/v/1/", "suffix": ".ts",
  "keys": [{"url": "https://cdn.example.com/v/1/key", "iv": null}],
  "maps": [],
  "segments": [{"u": "0", "d": 6.0, "k": 0}, {"u": "1", "d": 4.2, "k": 0}]
}
```

分片地址是 `prefix + u + suffix`。`k`、`m` 是 `keys`、`maps` 的下标，`r` 是字节范围，`x` 标记不连续点，都可省略。错误都是 502：`no_direct_line`（没有可用线路）、`not_assemblable`（直播、带保护、过大或地址不合规）、`upstream_failed`（读清单失败）。播放失败时向 `report_url` 上报，后台会丢掉缓存的表。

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
| `line` | 可选的线路序号，从 0 开始。指定后优先于 `q`，用于切换同清晰度的不同线路，越界返回无可用线路 |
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

修改一个源的设置。字段都可以省略；出现不认识的字段回 400。回应是修改后的源（不含能力表等附加字段）。

```json
{"crawl_enabled": true, "embed_template": "https://www.example.net/embed/{id}"}
```

| 字段 | 说明 |
| --- | --- |
| `crawl_enabled` | 是否参与定时抓取。不在收录范围内的源不能打开（409，`not_eligible`） |
| `embed_template` | 源站官方嵌入播放页的地址模板：HTTPS 地址。`{id}` 代表作品编号，`{episode}` 代表已知分集编号，至少包含其中一个。单独填写 `{page}` 可测试经过地址校验的源站作品页。`null` 或空字符串表示清除 |
| `embed_mode` | 嵌入框的沙箱档位：`strict`（默认）或 `relaxed`（多放开弹窗和表单，来路只带本站域名）。其他值回 400。改后需重新检查 |
| `assemble_playlists` | 布尔。打开后，“只差播放清单”的源改判为直接播，由浏览器按分片地址表拼清单。改后需重新检查 |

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

### `POST /api/v1/admin/sources/{key}/thumbnails`

立即给这个源做一批封面小图，做完才返回。正文可以省略。

```json
{"limit": 50}
```

`limit` 是 1 到 500，默认 50。只处理还没有小图的作品；失败过的七天内不重试。回应：

```json
{"made": 12, "failed": 1, "disk_full": false}
```

`disk_full` 表示小图的磁盘用量到了上限，这一批提前停了。错误：409 `thumbnails_disabled`（这台后台没有配置小图目录）。平时不需要手动调用：每轮定时抓取之后会自动补。

### `POST /api/v1/admin/sources/{key}/vision`

立即让模型看这个源的一批封面，看完才返回。正文可以省略。

```json
{"limit": 20}
```

`limit` 是 1 到 200，默认 20；同样受每天额度的限制。回应：

```json
{"done": 18, "flagged": 0, "failed": 2, "daily_limit": false, "outage": false}
```

`done` 是看过并写入结论的条数，`flagged` 是其中被标记为不展示的，`failed` 是封面取不到或回答用不了的；`daily_limit` 表示今天的额度不够这一批，`outage` 表示模型服务不通、这一批提前停了。错误：409 `vision_disabled`（没有配置模型）。平时不需要手动调用：每轮定时抓取之后会自动看一批。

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
