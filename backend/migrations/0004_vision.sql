-- 封面识别：便宜的图像模型看一眼封面，补出地域、肤色和几个看得见的标签。
-- 这里只记结论和状态，图片不进数据库。

alter table items
    -- 识别的状态：空（没看过）、done（看过，结论已写入）、failed（模型的回答用不了）。
    add column vision_state    text not null default ''
        check (vision_state in ('', 'done', 'failed')),
    add column vision_tried_at timestamptz,
    -- 模型给的标签，和源站标签分开记：重新抓取时源站标签会整体替换，这一份要留着。
    add column vision_tags     text[] not null default '{}',
    -- 不展示的原因。目前只有 minor：模型认为画面里的人像未成年人，一律不展示。
    add column flag            text not null default ''
        check (flag in ('', 'minor'));

create index items_vision_todo_idx on items (source_key, last_seen_at desc)
    where vision_state = '' and cover_url <> '';
create index items_vision_tried_idx on items (vision_tried_at) where vision_tried_at is not null;
