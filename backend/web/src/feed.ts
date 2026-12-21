import { useCallback, useEffect, useRef, useState } from "preact/hooks";

import { ApiError, recommend } from "./api";
import { profilePayload, seenIds } from "./profile";
import { getSettings } from "./storage";
import type { Tile } from "./types";

export interface Feed {
  tiles: Tile[];
  loading: boolean;
  /** 这一次加载失败的原因；已有的内容继续显示。 */
  error: string | null;
  /** 后台已经没有新的可给了。 */
  ended: boolean;
  loadMore: () => void;
  /** 丢掉现有内容，重新排一屏。 */
  refresh: () => void;
  remove: (id: number) => void;
}

const MAX_SEEN = 600;

/** 推荐流：一屏一屏向后台要，带上画像和已经见过的作品。 */
export function useFeed(mode: "grid" | "swipe", category: string | null, active: boolean): Feed {
  const settings = getSettings();
  // 这些变了，之前排的就不作数了。
  const key = [mode, category, settings.strength, settings.orientation, settings.watchableOnly, settings.excluded.join(",")].join("|");
  const [tiles, setTiles] = useState<Tile[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [ended, setEnded] = useState(false);
  const [generation, setGeneration] = useState(0);
  // relaxed：没看过的已经给完了，之后把以前看过的也排进来（只排除这个列表里已有的）。
  const state = useRef({ tiles, loading: false, ended: false, relaxed: false, controller: null as AbortController | null });
  state.current.tiles = tiles;

  const loadMore = useCallback(() => {
    const current = state.current;
    if (current.loading || current.ended) return;
    current.loading = true;
    setLoading(true);
    setError(null);
    const controller = new AbortController();
    current.controller = controller;
    const loaded = current.tiles.map((tile) => tile.id);
    const seen = (current.relaxed ? loaded : [...new Set([...seenIds(), ...loaded])]).slice(-MAX_SEEN);
    let again = false;
    const now = getSettings();
    recommend(
      {
        mode,
        category,
        limit: mode === "swipe" ? 8 : 30,
        seen,
        exclude_categories: now.excluded,
        watchable: now.watchableOnly,
        profile: profilePayload(),
      },
      controller.signal,
    )
      .then((page) => {
        if (controller.signal.aborted) return;
        const known = new Set(state.current.tiles.map((tile) => tile.id));
        const fresh = page.items.filter((tile) => !known.has(tile.id));
        if (fresh.length === 0 && !current.relaxed && seen.length > loaded.length) {
          // 新的没有了：不让列表空着，回头把看过的也给出来。分类里内容少的时候尤其需要。
          current.relaxed = true;
          again = true;
        } else if (fresh.length === 0) {
          current.ended = true;
          setEnded(true);
        } else {
          setTiles((before) => [...before, ...fresh]);
        }
      })
      .catch((reason: unknown) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setError(reason instanceof ApiError ? reason.message : "加载失败");
      })
      .finally(() => {
        if (current.controller === controller) {
          current.loading = false;
          setLoading(false);
          if (again) loadMore();
        }
      });
  }, [mode, category]);

  // 条件变了或用户要求换一批：清空重来。
  useEffect(() => {
    const current = state.current;
    current.controller?.abort();
    current.loading = false;
    current.ended = false;
    current.relaxed = false;
    current.tiles = [];
    setTiles([]);
    setEnded(false);
    setError(null);
    setLoading(false);
    if (active) loadMore();
    return () => current.controller?.abort();
  }, [key, generation]);

  // 之前不在前台、现在切回来而且还没有内容：补上第一屏。
  useEffect(() => {
    if (active && state.current.tiles.length === 0) loadMore();
  }, [active]);

  return {
    tiles,
    loading,
    error,
    ended,
    loadMore,
    refresh: () => setGeneration((n) => n + 1),
    remove: (id) => setTiles((before) => before.filter((tile) => tile.id !== id)),
  };
}
