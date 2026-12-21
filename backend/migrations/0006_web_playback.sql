-- 作品落地页比一次取到的播放地址活得久。不要用分片或带签名的媒体地址填这个字段。
alter table items add column landing_url text not null default '';
update items i set landing_url=d.page_url from item_details d
where i.id=d.item_id and d.page_url <> '';
update items i set landing_url=p.url from (
    select distinct on (item_id) item_id, url from probe_samples
    where kind='page' and url <> '' order by item_id, resolved_at desc
) p where i.id=p.item_id and i.landing_url='';

-- 只由管理员确认的检查写入，不存媒体地址。插件升级、到期或站点停用后不能沿用。
create table item_playback (
    item_id bigint not null references items(id) on delete cascade,
    client_class text not null check (client_class in ('desktop','android','ios')),
    script_sha256 text not null,
    way text not null check (way in ('direct','embed')),
    embed_url text,
    tested_at timestamptz not null default now(),
    primary key (item_id, client_class)
);
create view recent_playback as
    select p.* from item_playback p join items i on i.id=p.item_id
    join sources s on s.key=i.source_key and s.script_sha256=p.script_sha256
    where p.tested_at>now()-interval '7 days' and i.media_kind in ('video','voice');
