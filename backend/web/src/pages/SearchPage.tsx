import { useEffect, useRef, useState } from "preact/hooks";

import { ApiError, catalog, search } from "../api";
import { CategoryTabs } from "../components/CategoryTabs";
import { Grid } from "../components/Grid";
import { GridSkeleton, Notice, Spinner } from "../components/Status";
import { type Route, itemHref, tabHref } from "../hooks";
import { Icon } from "../icons";
import type { Tile } from "../types";

export function SearchPage({ route, active }: { route: Route; active: boolean }) {
  const query = route.tab === "search" ? route.query : "";
  const [text, setText] = useState(query);
  const category = route.category;
  const [suggestions, setSuggestions] = useState<Record<string, string[]>>({});
  const tags = suggestions[category ?? "all"] ?? [];
  const [tiles, setTiles] = useState<Tile[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const controller = useRef<AbortController | null>(null);
  const shown = useRef<{ query: string; category: string | null } | null>(null);

  useEffect(() => {
    const abort = new AbortController();
    catalog(abort.signal).then(
      (value) => {
        setSuggestions(value.suggestions ?? { all: value.tags.map(({ tag }) => tag) });
      },
      () => undefined,
    );
    return () => abort.abort();
  }, []);

  const load = (offset: number) => {
    controller.current?.abort();
    const abort = new AbortController();
    controller.current = abort;
    setLoading(true);
    setError(null);
    search(query, offset, abort.signal, category)
      .then((page) => {
        if (abort.signal.aborted) return;
        setTiles((before) => (offset === 0 ? page.items : [...before, ...page.items.filter((tile) => !before.some((old) => old.id === tile.id))]));
        setNext(page.next_offset);
        setLoading(false);
      })
      .catch((reason: unknown) => {
        if (abort.signal.aborted || (reason instanceof DOMException && reason.name === "AbortError")) return;
        setError(reason instanceof ApiError ? reason.message : "搜索失败");
        setLoading(false);
      });
  };

  // 地址里的搜索词变了（提交、点标签、前进后退）：重新搜。打开详情时不动。
  useEffect(() => {
    if (route.tab !== "search") return;
    if (shown.current?.query === query && shown.current.category === category) return;
    if (shown.current?.query !== query) setText(query);
    shown.current = { query, category };
    setTiles([]);
    setNext(null);
    if (query) load(0);
    else {
      controller.current?.abort();
      setLoading(false);
      setError(null);
    }
  }, [route.tab, query, category]);

  useEffect(() => {
    if (active && !query) input.current?.focus({ preventScroll: true });
  }, [active]);

  const submit = (event: Event) => {
    event.preventDefault();
    const value = text.trim().slice(0, 64);
    location.hash = tabHref("search", value, category);
    input.current?.blur();
  };

  return (
    <div class="page">
      <form class="search-form" role="search" onSubmit={submit}>
        <Icon name="search" width="18" height="18" />
        <input
          ref={input}
          type="search"
          name="q"
          value={text}
          maxLength={64}
          placeholder="搜标题或标签"
          aria-label="搜索"
          autocomplete="off"
          enterkeyhint="search"
          onInput={(event) => setText(event.currentTarget.value)}
        />
        {text && (
          <button
            type="button"
            class="icon-button"
            aria-label="清空"
            onClick={() => {
              setText("");
              location.hash = tabHref("search", "", category);
              input.current?.focus();
            }}
          >
            <Icon name="close" width="18" height="18" />
          </button>
        )}
      </form>
      <CategoryTabs selected={category} select={(key) => { location.hash = tabHref("search", query, key); }} />
      {!query && (
        <section class="page-section">
          <h2>常见标签</h2>
          {tags.length === 0 ? (
            <p class="muted">输入关键词开始搜索。</p>
          ) : (
            <div class="chips is-wrap">
              {tags.slice(0, 40).map((tag) => (
                <a class="chip is-tag" key={tag} href={tabHref("search", tag, category)}>
                  {tag}
                </a>
              ))}
            </div>
          )}
        </section>
      )}
      {query && tiles.length === 0 && loading && <GridSkeleton />}
      {query && tiles.length === 0 && !loading && error && <Notice title="搜索没成功" detail={error} action={{ label: "重试", run: () => load(0) }} />}
      {query && tiles.length === 0 && !loading && !error && <Notice title={`没有找到“${query}”`} detail="换个说法试试，或者从常见标签里挑一个。" />}
      {tiles.length > 0 && <Grid tiles={tiles} hrefFor={(tile) => itemHref(tile.id, route)} />}
      {tiles.length > 0 && loading && <Spinner />}
      {tiles.length > 0 && !loading && error && <Notice title="后面的没能加载出来" detail={error} action={{ label: "重试", run: () => next !== null && load(next) }} />}
      {tiles.length > 0 && !loading && !error && next !== null && (
        <div class="page-more">
          <button type="button" class="button" onClick={() => load(next)}>
            加载更多
          </button>
        </div>
      )}
    </div>
  );
}
