import { useEffect, useRef, useState } from "preact/hooks";

import { catalog } from "../api";
import { Grid } from "../components/Grid";
import { GridSkeleton, Notice, Spinner } from "../components/Status";
import { useFeed } from "../feed";
import { type Route, itemHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { categoryLabel } from "../labels";
import { updateSettings } from "../storage";
import type { Catalog } from "../types";
import { Swipe } from "./Swipe";

export function Home({ route, active }: { route: Route; active: boolean }) {
  const settings = useStorage();
  const [category, setCategory] = useState<string | null>(null);
  const [categories, setCategories] = useState<Catalog["categories"]>([]);
  const mode = settings.mode;

  useEffect(() => {
    const controller = new AbortController();
    catalog(controller.signal).then(
      (value) => setCategories(value.categories),
      () => undefined,
    );
    return () => controller.abort();
  }, []);

  const visible = categories.filter((entry) => !settings.excluded.includes(entry.key));
  // 选中的分类被关掉或没有内容了：回到全部。
  useEffect(() => {
    if (category && categories.length > 0 && !visible.some((entry) => entry.key === category)) setCategory(null);
  }, [category, categories, settings.excluded]);

  return (
    <div class={mode === "swipe" ? "home is-swipe" : "home"}>
      <header class="home-bar">
        <nav class="chips" aria-label="分类">
          <button type="button" class="chip" aria-pressed={category === null} onClick={() => setCategory(null)}>
            推荐
          </button>
          {visible.map((entry) => (
            <button
              type="button"
              class="chip"
              key={entry.key}
              aria-pressed={category === entry.key}
              onClick={() => setCategory(entry.key)}
            >
              {categoryLabel(entry.key)}
            </button>
          ))}
        </nav>
        <div class="segmented" role="group" aria-label="浏览方式">
          <button type="button" aria-pressed={mode === "grid"} onClick={() => updateSettings({ mode: "grid" })} aria-label="格子">
            <Icon name="grid" width="18" height="18" />
          </button>
          <button type="button" aria-pressed={mode === "swipe"} onClick={() => updateSettings({ mode: "swipe" })} aria-label="沉浸">
            <Icon name="swipe" width="18" height="18" />
          </button>
        </div>
      </header>
      {mode === "grid" ? (
        <GridFeed route={route} category={category} active={active} />
      ) : (
        <Swipe route={route} category={category} active={active && route.item === null} />
      )}
    </div>
  );
}

function GridFeed({ route, category, active }: { route: Route; category: string | null; active: boolean }) {
  const feed = useFeed("grid", category, active);
  const sentinel = useRef<HTMLDivElement>(null);

  // 快滚到底时接着要下一屏。
  useEffect(() => {
    const element = sentinel.current;
    if (!element || !active) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) feed.loadMore();
      },
      { rootMargin: "900px 0px" },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [feed.loadMore, active, feed.tiles.length]);

  const empty = feed.tiles.length === 0;
  return (
    <div class="feed">
      {!empty && (
        <div class="feed-tools">
          <button type="button" class="button is-quiet" onClick={feed.refresh} disabled={feed.loading}>
            <Icon name="refresh" width="16" height="16" />
            换一批
          </button>
        </div>
      )}
      {empty && feed.loading && <GridSkeleton />}
      {empty && !feed.loading && feed.error && (
        <Notice title="没能加载出来" detail={feed.error} action={{ label: "重试", run: feed.loadMore }} />
      )}
      {empty && !feed.loading && !feed.error && feed.ended && (
        <Notice
          title="暂时没有可以看的内容"
          detail={
            category
              ? "这个分类里的内容都看过了，或者在这台设备上还看不了。"
              : "内容都看过了，或者在这台设备上还没有通过直连检查的来源。"
          }
          action={{ label: "再试一次", run: feed.refresh }}
        />
      )}
      {!empty && <Grid tiles={feed.tiles} hrefFor={(tile) => itemHref(tile.id, route)} onDismiss={(tile) => feed.remove(tile.id)} />}
      {!empty && feed.loading && <Spinner />}
      {!empty && feed.error && (
        <Notice title="后面的没能加载出来" detail={feed.error} action={{ label: "重试", run: feed.loadMore }} />
      )}
      {!empty && feed.ended && <p class="feed-end">没有更多了</p>}
      <div ref={sentinel} class="sentinel" />
    </div>
  );
}
