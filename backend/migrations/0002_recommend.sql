-- 第二期：推荐要用到的数据。
-- 仍然只有文字、地址和计数；没有任何二进制列。

-- 标题搜索用的三元组索引。
create extension if not exists pg_trgm;

alter table items
    -- 归一后的标签：各站写法不同的同一个意思合成一个，推荐和搜索都用它。
    add column tags        text[] not null default '{}',
    -- 封面方向：portrait、landscape、square；不知道时为空。
    add column orientation text not null default ''
        check (orientation in ('', 'portrait', 'landscape', 'square')),
    -- 地域和肤色。先由规则从源站标签和分类里得出，第三期由封面模型补缺。
    add column region      text not null default ''
        check (region in ('', 'jp', 'cn', 'kr', 'sea', 'western', 'latin', 'other')),
    add column skin        text not null default ''
        check (skin in ('', 'fair', 'tan', 'dark')),
    -- region 和 skin 是谁给的：rule（规则）或 model（封面模型）。
    add column facet_source text not null default ''
        check (facet_source in ('', 'rule', 'model')),
    -- 在源站热门榜里的名次（1 起）和最近一次在榜的时间。不在榜为空。
    add column hot_rank    integer check (hot_rank is null or hot_rank > 0),
    add column hot_seen_at timestamptz,
    -- 入库时定下的随机数：按它取一段，就是一份便宜的随机样本。
    add column shuffle     real not null default random();

create index items_category_shuffle_idx on items (category, shuffle);
create index items_category_hot_idx on items (category, hot_rank, hot_seen_at desc)
    where hot_rank is not null;
create index items_tags_idx on items using gin (tags);
create index items_title_trgm_idx on items using gin (title gin_trgm_ops);

-- 站内的打开和喜欢次数。只有计数，不记是谁。
create table item_stats (
    item_id    bigint primary key references items (id) on delete cascade,
    opens      bigint not null default 0,
    likes      bigint not null default 0,
    updated_at timestamptz not null default now()
);

-- 阅读内容的地址缓存：漫画一话的图片地址清单。只存地址，所有人共用。
create table page_lists (
    item_id     bigint not null references items (id) on delete cascade,
    chapter     text not null,
    pages       jsonb not null,
    resolved_at timestamptz not null default now(),
    expires_at  timestamptz not null,
    primary key (item_id, chapter)
);

-- 小说正文的限时缓存。纯文本，到期即删。
create table text_chapters (
    item_id     bigint not null references items (id) on delete cascade,
    chapter     text not null,
    title       text not null default '',
    paragraphs  jsonb not null,
    resolved_at timestamptz not null default now(),
    expires_at  timestamptz not null,
    primary key (item_id, chapter)
);

-- 作品在源站的页面地址与分集目录的缓存（“去源站看”和选集用）。
create table item_details (
    item_id     bigint primary key references items (id) on delete cascade,
    page_url    text not null default '',
    chapters    jsonb not null default '[]',
    description text not null default '',
    resolved_at timestamptz not null default now(),
    expires_at  timestamptz not null
);
