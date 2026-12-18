import { useEffect, useRef, useState } from "preact/hooks";

import { playUrl } from "../api";
import { canHover } from "../hooks";
import { Icon } from "../icons";
import { KIND_LABELS, categoryLabel, formatDuration } from "../labels";
import { recordImpression } from "../profile";
import { getSettings, isFavourite } from "../storage";
import type { Tile as TileData } from "../types";
import { type Attached, attach } from "../video";

/** 封面的显示比例：知道就用真实的，否则按形态给一个常见值。限制在合理范围内。 */
export function tileAspect(tile: TileData): number {
  const known = tile.cover.aspect;
  const upright = tile.kind === "comic" || tile.kind === "novel";
  const aspect = known && known > 0 && tile.cover.url ? known : upright ? 0.72 : 16 / 9;
  return Math.min(1.9, Math.max(0.68, aspect));
}

// 所有格子共用一个观察器：进入视野过半就算展示了一次。
const seenBy = new WeakMap<Element, TileData>();
let observer: IntersectionObserver | null = null;
function watch(element: Element, tile: TileData): () => void {
  observer ??= new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const data = seenBy.get(entry.target);
        if (entry.isIntersecting && data) {
          recordImpression(data);
          observer?.unobserve(entry.target);
        }
      }
    },
    { threshold: 0.5 },
  );
  seenBy.set(element, tile);
  observer.observe(element);
  return () => observer?.unobserve(element);
}

// 同一时刻只预览一条。
let stopCurrentPreview: (() => void) | null = null;

interface Props {
  tile: TileData;
  href: string;
  onMenu: (tile: TileData, anchor: HTMLElement) => void;
}

export function Tile({ tile, href, onMenu }: Props) {
  const root = useRef<HTMLElement>(null);
  const video = useRef<HTMLVideoElement>(null);
  const [coverFailed, setCoverFailed] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const [playing, setPlaying] = useState(false);

  useEffect(() => (root.current ? watch(root.current, tile) : undefined), [tile]);

  // 悬停预览：只在有鼠标的设备上，只对能直接播的视频。播的是正片开头，静音。
  const previewable = tile.kind === "video" && tile.way === "direct" && tile.play !== undefined;
  useEffect(() => {
    if (!previewing || !video.current || !tile.play) return;
    let attached: Attached | null = null;
    const element = video.current;
    const stop = () => setPreviewing(false);
    stopCurrentPreview?.();
    stopCurrentPreview = stop;
    attached = attach(element, playUrl(tile.play.url), null, stop);
    void element.play().catch(() => undefined);
    return () => {
      if (stopCurrentPreview === stop) stopCurrentPreview = null;
      attached?.detach();
      setPlaying(false);
    };
  }, [previewing, tile]);

  const timer = useRef<number>();
  const enter = () => {
    if (!previewable || !canHover() || !getSettings().hoverPreview) return;
    window.clearTimeout(timer.current);
    // 鼠标只是路过时不启动。
    timer.current = window.setTimeout(() => setPreviewing(true), 450);
  };
  const leave = () => {
    window.clearTimeout(timer.current);
    setPreviewing(false);
  };
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const duration = formatDuration(tile.duration_seconds);
  const favourite = isFavourite(tile.id);
  return (
    <article class="tile" ref={root} onMouseEnter={enter} onMouseLeave={leave}>
      <a class="tile-link" href={href} aria-label={tile.title}>
        <div class="tile-cover" style={{ aspectRatio: String(tileAspect(tile)) }}>
          {!tile.cover.url && tile.kind === "novel" ? (
            // 没有封面的小说：用书名做一张文字封面。
            <div class="tile-cover-text" aria-hidden="true">
              <span>{tile.title}</span>
            </div>
          ) : coverFailed || !tile.cover.url ? (
            <div class="tile-cover-missing" aria-hidden="true">
              {KIND_LABELS[tile.kind]}
            </div>
          ) : (
            <img
              src={tile.cover.url}
              alt=""
              loading="lazy"
              decoding="async"
              referrerpolicy="no-referrer"
              onError={() => setCoverFailed(true)}
            />
          )}
          {previewing && (
            <video
              ref={video}
              class={playing ? "tile-preview is-playing" : "tile-preview"}
              muted
              playsInline
              loop
              preload="auto"
              disablePictureInPicture
              onPlaying={() => setPlaying(true)}
            />
          )}
          <span class="badge badge-kind">
            {KIND_LABELS[tile.kind]}
            {duration && <span class="badge-sep">{duration}</span>}
          </span>
          {tile.way === "external" && (
            <span class="badge badge-way">
              <Icon name="external" width="12" height="12" />
              去源站看
            </span>
          )}
          {favourite && (
            <span class="badge badge-fav" aria-label="已收藏">
              <Icon name="heart" filled width="12" height="12" />
            </span>
          )}
        </div>
        <h3 class="tile-title">{tile.title}</h3>
      </a>
      <div class="tile-meta">
        <span class="tile-category">{categoryLabel(tile.category)}</span>
        {tile.tags.length > 0 && <span class="tile-tag">{tile.tags.slice(0, 2).join(" · ")}</span>}
        <button
          type="button"
          class="icon-button tile-menu"
          aria-label={`更多操作：${tile.title}`}
          onClick={(event) => onMenu(tile, event.currentTarget)}
        >
          <Icon name="more" width="18" height="18" stroke-width="3" />
        </button>
      </div>
    </article>
  );
}
