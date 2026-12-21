import { useEffect, useRef } from "preact/hooks";

import { CategoryTabs } from "../components/CategoryTabs";
import { Grid } from "../components/Grid";
import { GridSkeleton, Notice, Spinner } from "../components/Status";
import { useFeed } from "../feed";
import { type Route, itemHref, tabHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { updateSettings } from "../storage";
import { Swipe } from "./Swipe";

export function Home({ route, active }: { route: Route; active: boolean }) {
  const settings = useStorage();
  // 隐藏时保留列表和滚动位置。后退恢复原分类，主导航的 #/ 明确回到综合。
  const lastCategory = useRef(route.tab === "home" ? route.category : null);
  if (active) lastCategory.current = route.category;
  const category = lastCategory.current;
  const select = (next: string | null) => {
    // 切换筛选只更新当前地址，不给每次点选新增一条后退记录。
    if (next !== category) location.replace(tabHref("home", "", next));
  };
  const mode = settings.mode;

  return (
    <div class={mode === "swipe" ? "home is-swipe" : "home"}>
      <header class="home-bar">
        <CategoryTabs selected={category} select={select} />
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
        <GridFeed key={category ?? "all"} route={route} category={category} active={active} />
      ) : (
        <Swipe key={category ?? "all"} route={route} category={category} active={active} />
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
