-- 第一期的数据结构。
-- 后台只存文字、地址和计数：视频、音频和原图从不落到这里。

-- 源：仓库里的每个站点插件一行。默认 pending，过了直连检查才会出现在推荐里。
create table sources (
    key            text primary key check (key ~ '^[A-Za-z0-9_-]{1,100}$'),
    name           text not null,
    kind           text not null,
    category       text not null,
    version        text not null,
    script_sha256  text not null,
    -- 插件是否还在当前的插件包里。
    present        boolean not null default true,
    -- 是否在收录范围内：ok，或不收录的原因（分类不收、需要登录、只提供资料等）。
    eligibility    text not null default 'ok',
    status         text not null default 'pending'
                   check (status in ('pending', 'admitted', 'suspended', 'rejected')),
    status_reason  text not null default '',
    -- 能力表是按哪一版插件测出来的。与 script_sha256 不同表示插件更新后还没重测。
    tested_sha256  text,
    admitted_at    timestamptz,
    crawl_enabled  boolean not null default false,
    -- 源站官方嵌入播放页的地址模板，{id} 处填作品编号。
    embed_template text,
    created_at     timestamptz not null default now(),
    updated_at     timestamptz not null default now()
);

-- 源能力表：这个源的这部分内容，在这类浏览器上用哪种看法。没有记录等于不展示。
create table source_capabilities (
    source_key    text not null references sources (key) on delete cascade,
    part          text not null check (part in ('cover', 'video', 'audio', 'image')),
    client_class  text not null check (client_class in ('ios', 'android', 'desktop')),
    way           text not null check (way in ('direct', 'embed', 'external', 'hidden')),
    confidence    text not null check (confidence in ('verified', 'reachable', 'none')),
    -- 清单过不去但分片能直连：只差播放清单这一步。
    playlist_only boolean not null default false,
    tested        integer not null,
    passed        integer not null,
    run_id        uuid,
    evidence      jsonb not null default '{}',
    tested_at     timestamptz not null default now(),
    primary key (source_key, part, client_class)
);

-- 作品目录：列表页上的一格。
create table items (
    id               bigint generated always as identity primary key,
    source_key       text not null references sources (key) on delete cascade,
    source_item_id   text not null,
    media_kind       text not null,
    category         text not null,
    title            text not null,
    subtitle         text not null default '',
    -- 封面在源站的地址。
    cover_url        text not null default '',
    cover_aspect     real,
    duration_seconds integer,
    language         text not null default '',
    source_tags      jsonb not null default '[]',
    authors          jsonb not null default '[]',
    first_seen_at    timestamptz not null default now(),
    last_seen_at     timestamptz not null default now(),
    unique (source_key, source_item_id)
);
create index items_recent_idx on items (last_seen_at desc, id desc);
create index items_source_idx on items (source_key, last_seen_at desc, id desc);

create table crawl_runs (
    id            bigint generated always as identity primary key,
    source_key    text not null references sources (key) on delete cascade,
    feed_key      text not null,
    page          integer not null,
    status        text not null check (status in ('ok', 'failed')),
    seen          integer not null default 0,
    added         integer not null default 0,
    filtered      integer not null default 0,
    error_code    text not null default '',
    error_message text not null default '',
    started_at    timestamptz not null,
    finished_at   timestamptz not null default now()
);
create index crawl_runs_source_idx on crawl_runs (source_key, finished_at desc);

-- 播放地址缓存：只存地址，所有人共用。
create table play_urls (
    item_id     bigint not null references items (id) on delete cascade,
    episode     text not null,
    lines       jsonb not null,
    resolved_at timestamptz not null default now(),
    expires_at  timestamptz not null,
    primary key (item_id, episode)
);

-- 每个源每天的播放计数：跳转次数、用户上报的失败次数、取地址失败次数。
create table play_stats (
    source_key     text not null references sources (key) on delete cascade,
    client_class   text not null check (client_class in ('ios', 'android', 'desktop')),
    day            date not null,
    redirects      bigint not null default 0,
    failures       bigint not null default 0,
    resolve_errors bigint not null default 0,
    primary key (source_key, client_class, day)
);

-- 探针：一次检查（run）取若干样本，每台设备对每个样本交一份结果。
create table probe_runs (
    id            uuid primary key,
    source_key    text not null references sources (key) on delete cascade,
    script_sha256 text not null,
    -- 检查页链接里的口令，只存摘要。
    token_sha256  text not null,
    note          text not null default '',
    created_at    timestamptz not null default now()
);
create index probe_runs_source_idx on probe_runs (source_key, created_at desc);

create table probe_samples (
    id          bigint generated always as identity primary key,
    run_id      uuid not null references probe_runs (id) on delete cascade,
    item_id     bigint references items (id) on delete set null,
    kind        text not null check (kind in ('cover', 'video', 'audio', 'image', 'embed', 'page')),
    format      text not null default '' check (format in ('', 'file', 'hls')),
    url         text not null,
    detail      jsonb not null default '{}',
    resolved_at timestamptz not null default now()
);
create index probe_samples_run_idx on probe_samples (run_id, id);

create table probe_results (
    id           bigint generated always as identity primary key,
    run_id       uuid not null references probe_runs (id) on delete cascade,
    sample_id    bigint not null references probe_samples (id) on delete cascade,
    client_class text not null check (client_class in ('ios', 'android', 'desktop')),
    -- 一台设备的一次访问。
    session      text not null check (session ~ '^[A-Za-z0-9_-]{8,64}$'),
    -- 是否来自模拟环境（自动化浏览器），不是真机。
    emulated     boolean not null,
    outcome      text not null
                 check (outcome in ('played', 'reachable', 'failed', 'unsupported', 'skipped')),
    evidence     jsonb not null default '{}',
    user_agent   text not null default '',
    created_at   timestamptz not null default now(),
    updated_at   timestamptz not null default now(),
    unique (sample_id, session)
);
create index probe_results_run_idx on probe_results (run_id, sample_id);
