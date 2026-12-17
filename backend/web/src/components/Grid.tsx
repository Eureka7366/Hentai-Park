import { useEffect, useMemo, useRef, useState } from "preact/hooks";

import { recordDislike, recordFavourite } from "../profile";
import { sendEvents } from "../api";
import { getSettings, isFavourite, toggleFavourite } from "../storage";
import { toast } from "../toast";
import type { Tile as TileData } from "../types";
import { Tile, tileAspect } from "./Tile";

function columnsFor(width: number): number {
  if (width < 520) return 2;
  if (width < 840) return 3;
  if (width < 1240) return 4;
  if (width < 1680) return 5;
  return 6;
}

interface Props {
  tiles: TileData[];
  hrefFor: (tile: TileData) => string;
  /** 用户点了“不感兴趣”：把它从列表里拿掉。 */
  onDismiss?: (tile: TileData) => void;
}

/**
 * 瀑布式的格子。每条放进当前最矮的一列：封面的比例事先知道，所以图片加载前就排好了，
 * 往后追加也不会让已经显示的格子挪位置。
 */
export function Grid({ tiles, hrefFor, onDismiss }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const [count, setCount] = useState(() => columnsFor(window.innerWidth));
  const [menu, setMenu] = useState<{ tile: TileData; anchor: HTMLElement } | null>(null);

  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setCount(columnsFor(entry.contentRect.width));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const columns = useMemo(() => {
    const lists: TileData[][] = Array.from({ length: count }, () => []);
    const heights = new Array<number>(count).fill(0);
    for (const tile of tiles) {
      let shortest = 0;
      for (let index = 1; index < count; index += 1) {
        if ((heights[index] ?? 0) < (heights[shortest] ?? 0) - 0.01) shortest = index;
      }
      lists[shortest]?.push(tile);
      // 高度以列宽为单位：封面高度加上标题和标签占的大致高度。
      heights[shortest] = (heights[shortest] ?? 0) + 1 / tileAspect(tile) + 0.42;
    }
    return lists;
  }, [tiles, count]);

  return (
    <div class="grid" ref={host} style={{ "--columns": String(count) }}>
      {columns.map((column, index) => (
        <div class="grid-column" key={index}>
          {column.map((tile) => (
            <Tile key={tile.id} tile={tile} href={hrefFor(tile)} onMenu={(tile, anchor) => setMenu({ tile, anchor })} />
          ))}
        </div>
      ))}
      {menu && (
        <TileMenu
          tile={menu.tile}
          anchor={menu.anchor}
          canDismiss={onDismiss !== undefined}
          onClose={() => {
            menu.anchor.focus();
            setMenu(null);
          }}
          onDismiss={() => {
            recordDislike(menu.tile);
            onDismiss?.(menu.tile);
            setMenu(null);
            toast("好的，会少推荐这类内容");
          }}
        />
      )}
    </div>
  );
}

/** 收藏一条作品（或取消），并让画像和站内热度知道。 */
export function flipFavourite(tile: TileData): boolean {
  const on = toggleFavourite(tile.id);
  recordFavourite(tile, on);
  if (!getSettings().incognito) sendEvents(on ? { likes: [tile.id] } : { unlikes: [tile.id] });
  toast(on ? "已收藏" : "已取消收藏");
  return on;
}

function TileMenu(props: {
  tile: TileData;
  anchor: HTMLElement;
  canDismiss: boolean;
  onClose: () => void;
  onDismiss: () => void;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState<{ top: number; left: number } | null>(null);

  useEffect(() => {
    const rect = props.anchor.getBoundingClientRect();
    const width = 188;
    const height = props.canDismiss ? 104 : 56;
    setPosition({
      top: rect.bottom + height + 8 > window.innerHeight ? rect.top - height - 6 : rect.bottom + 6,
      left: Math.max(8, Math.min(window.innerWidth - width - 8, rect.right - width)),
    });
    const close = (event: Event) => {
      if (event instanceof KeyboardEvent ? event.key === "Escape" : !panel.current?.contains(event.target as Node)) {
        props.onClose();
      }
    };
    // 这次点击本身不算“点在外面”。
    const timer = window.setTimeout(() => {
      window.addEventListener("pointerdown", close);
      window.addEventListener("keydown", close);
      window.addEventListener("scroll", props.onClose, { capture: true, passive: true, once: true });
    });
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", close);
      window.removeEventListener("scroll", props.onClose, { capture: true });
    };
  }, []);

  useEffect(() => {
    if (position) panel.current?.querySelector("button")?.focus();
  }, [position]);

  const favourite = isFavourite(props.tile.id);
  return (
    <div
      class="menu"
      ref={panel}
      role="menu"
      style={position ? { top: `${position.top}px`, left: `${position.left}px` } : { visibility: "hidden" }}
    >
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          flipFavourite(props.tile);
          props.onClose();
        }}
      >
        {favourite ? "取消收藏" : "收藏"}
      </button>
      {props.canDismiss && (
        <button type="button" role="menuitem" onClick={props.onDismiss}>
          不感兴趣
        </button>
      )}
    </div>
  );
}
