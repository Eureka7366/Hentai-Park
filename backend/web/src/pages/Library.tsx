import { useEffect, useState } from "preact/hooks";

import { ApiError, lookup } from "../api";
import { Grid } from "../components/Grid";
import { GridSkeleton, Notice } from "../components/Status";
import { type Route, itemHref, useStorage } from "../hooks";
import { clearHistory, getFavourites, getHistory } from "../storage";
import type { Tile } from "../types";

const SHOWN = 200;

export function Library({ route, active }: { route: Route; active: boolean }) {
  useStorage();
  const [tab, setTab] = useState<"favourites" | "history">("favourites");
  const ids = (tab === "favourites" ? getFavourites() : getHistory()).slice(-SHOWN).reverse();
  const key = ids.join(",");
  const [tiles, setTiles] = useState<Tile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!active) return;
    if (ids.length === 0) {
      setTiles([]);
      setError(null);
      return;
    }
    const controller = new AbortController();
    setError(null);
    lookup(ids, controller.signal).then(
      (page) => {
        const order = new Map(ids.map((id, index) => [id, index]));
        setTiles([...page.items].sort((x, y) => (order.get(x.id) ?? 0) - (order.get(y.id) ?? 0)));
      },
      (reason: unknown) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setError(reason instanceof ApiError ? reason.message : "加载失败");
      },
    );
    return () => controller.abort();
  }, [tab, key, active, attempt]);

  const missing = tiles ? ids.length - tiles.length : 0;
  return (
    <div class="page">
      <header class="page-head">
        <div class="segmented is-text" role="group" aria-label="收藏和历史">
          <button type="button" aria-pressed={tab === "favourites"} onClick={() => (setTiles(null), setTab("favourites"))}>
            收藏
          </button>
          <button type="button" aria-pressed={tab === "history"} onClick={() => (setTiles(null), setTab("history"))}>
            历史
          </button>
        </div>
        {tab === "history" && ids.length > 0 && (
          <button type="button" class="button is-quiet" onClick={clearHistory}>
            清空历史
          </button>
        )}
      </header>
      <p class="muted">收藏和历史只存在这台设备的浏览器里。</p>
      {error && <Notice title="没能加载出来" detail={error} action={{ label: "重试", run: () => setAttempt((n) => n + 1) }} />}
      {!error && tiles === null && <GridSkeleton count={6} />}
      {!error && tiles !== null && ids.length === 0 && (
        <Notice
          title={tab === "favourites" ? "还没有收藏" : "还没有看过的内容"}
          detail={tab === "favourites" ? "在作品上点心形就会收到这里。" : "打开过的作品会记在这里；无痕浏览时不记。"}
        />
      )}
      {!error && tiles !== null && tiles.length > 0 && <Grid tiles={tiles} hrefFor={(tile) => itemHref(tile.id, route)} />}
      {!error && tiles !== null && missing > 0 && <p class="muted">有 {missing} 条已经下架，或者在这台设备上看不了。</p>}
    </div>
  );
}
