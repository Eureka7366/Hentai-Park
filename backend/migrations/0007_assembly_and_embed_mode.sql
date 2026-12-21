-- 两个按源单独打开的开关，默认都关着，行为与之前一致。

-- 嵌入页的沙箱档位。strict：只允许脚本、同源和演示；relaxed：另外放行弹窗和表单，并带上本站的来路。
-- 改了档位之后要重新检查一次，能力表才会跟着变。
alter table sources add column embed_mode text not null default 'strict'
    check (embed_mode in ('strict', 'relaxed'));

-- “只差播放清单”的源：清单要来路而分片开放。打开后，后台把清单里的分片地址当作地址表发给浏览器，
-- 浏览器自己拼出清单，再直接向源站取分片。改了之后要重新写入一次能力表。
alter table sources add column assemble_playlists boolean not null default false;

-- 分片地址表的缓存。和 play_urls 一样只有地址和时长，没有任何媒体内容。
create table play_segments (
    item_id     bigint not null references items (id) on delete cascade,
    episode     text not null,
    body        jsonb not null,
    resolved_at timestamptz not null default now(),
    expires_at  timestamptz not null,
    primary key (item_id, episode)
);
create index play_segments_expiry_idx on play_segments (expires_at);
