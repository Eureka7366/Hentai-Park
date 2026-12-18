-- 小说正文和封面小图。
-- 数据库里仍然只有文字、地址和计数；封面小图的文件放在磁盘上的数据目录里，这里只记状态。

-- 小说的正文由后台自己发给浏览器，和浏览器类别无关，记作 text 这一部分。
alter table source_capabilities drop constraint source_capabilities_part_check;
alter table source_capabilities add constraint source_capabilities_part_check
    check (part in ('cover', 'video', 'audio', 'image', 'text'));

-- 小说一章的正文缓存。纯文字，所有人共用；过期后重新向源站取。
create table text_chapters (
    item_id    bigint not null references items (id) on delete cascade,
    chapter    text not null,
    title      text not null default '',
    paragraphs jsonb not null,
    -- 正文超过上限被截断了。
    truncated  boolean not null default false,
    fetched_at timestamptz not null default now(),
    expires_at timestamptz not null,
    primary key (item_id, chapter)
);

alter table items
    -- 封面小图的状态：空（没做）、ready（磁盘上有）、failed（取不到或不是图片）。
    add column thumb_state    text not null default ''
        check (thumb_state in ('', 'ready', 'failed')),
    -- 小图文件的字节数，用来控制磁盘占用。
    add column thumb_bytes    integer not null default 0 check (thumb_bytes >= 0),
    add column thumb_tried_at timestamptz;

create index items_thumb_todo_idx on items (source_key, last_seen_at desc)
    where thumb_state = '' and cover_url <> '';
create index items_thumb_ready_idx on items (thumb_tried_at) where thumb_state = 'ready';
