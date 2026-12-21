-- 作品总张数和首话张数独立于短期图片地址缓存。优先展示源站提供的总数。
alter table items
    add column page_count integer check (page_count > 0),
    add column first_page_count integer check (first_page_count > 0);

-- 旧清单只保留已解析的地址，达到解析上限时不能确定是否截断。
update items i set first_page_count = jsonb_array_length(p.pages)
from page_lists p left join item_details d on d.item_id = p.item_id
where i.id = p.item_id and i.media_kind = 'comic'
  and p.chapter = coalesce(d.chapters->0->>'id', '_')
  and jsonb_array_length(p.pages) between 1 and 999
  and jsonb_array_length(p.pages) <> 40;
