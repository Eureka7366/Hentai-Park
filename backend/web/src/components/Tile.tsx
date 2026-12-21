import { useEffect, useRef, useState } from "preact/hooks";

import { open, pageCount, playUrl, sendEvents } from "../api";
import { canHover } from "../hooks";
import { Icon } from "../icons";
import { KindIcon } from "./CategoryTabs";
import { formatDuration } from "../labels";
import { recordOpen, recordImpression } from "../profile";
import { toast } from "../toast";
import { addHistory, getSettings, isFavourite } from "../storage";
import type { Tile as TileData } from "../types";
import { blankBeside, openBeside } from "../sourceWindow";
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

// 没有封面的视频：格子快进入视野时，浏览器自己向源站取正片开头，静音放几秒，
// 然后把最后一帧留在格子里当封面，并断开连接。后台只给跳转，不碰视频。
const FRAME_SECONDS = 4;
const FRAME_PARALLEL = 2;
const FRAME_TIMEOUT_MS = 15_000;
let framesRunning = 0;
const framesWaiting: Array<() => void> = [];
function nextFrame() {
  while (framesRunning < FRAME_PARALLEL && framesWaiting.length > 0) framesWaiting.shift()?.();
}
/** 排队取画面，同时最多两条。返回的函数用于取消或提前结束。 */
function scheduleFrame(run: (done: () => void) => void): () => void {
  let state: "waiting" | "running" | "done" = "waiting";
  const finish = () => {
    if (state !== "running") return;
    state = "done";
    framesRunning -= 1;
    nextFrame();
  };
  const start = () => {
    state = "running";
    framesRunning += 1;
    run(finish);
  };
  framesWaiting.push(start);
  nextFrame();
  return () => {
    if (state === "waiting") {
      const index = framesWaiting.indexOf(start);
      if (index >= 0) framesWaiting.splice(index, 1);
      state = "done";
    } else {
      finish();
    }
  };
}

/** 用户开了“节省流量”就不自动取画面。 */
function savingData(): boolean {
  const connection = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection;
  return connection?.saveData === true;
}

type FrameStage = "idle" | "loading" | "playing" | "still" | "failed";

function FrameCover({ tile }: { tile: TileData }) {
  const box = useRef<HTMLDivElement>(null);
  const video = useRef<HTMLVideoElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [near, setNear] = useState(false);
  const [stage, setStage] = useState<FrameStage>("idle");

  useEffect(() => {
    const element = box.current;
    if (!element || savingData()) return;
    const nearby = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setNear(true);
          nearby.disconnect();
        }
      },
      { rootMargin: "200px" },
    );
    nearby.observe(element);
    return () => nearby.disconnect();
  }, []);

  useEffect(() => {
    const play = tile.play;
    if (!near || !play) return;
    let stop = () => undefined as void;
    const cancel = scheduleFrame((done) => {
      const element = video.current;
      if (!element) return done();
      let over = false;
      let attached: Attached | null = null;
      let timer = 0;
      const end = (keep: boolean) => {
        if (over) return;
        over = true;
        window.clearTimeout(timer);
        const target = canvas.current;
        if (keep && target && element.videoWidth > 0) {
          target.width = element.videoWidth;
          target.height = element.videoHeight;
          target.getContext("2d")?.drawImage(element, 0, 0);
          setStage("still");
        } else {
          setStage("failed");
        }
        element.ontimeupdate = element.onended = element.onplaying = null;
        attached?.detach();
        done();
      };
      stop = () => end(false);
      setStage("loading");
      element.onplaying = () => setStage("playing");
      element.ontimeupdate = () => {
        if (element.currentTime >= FRAME_SECONDS) end(true);
      };
      element.onended = () => end(true);
      timer = window.setTimeout(() => end(element.currentTime > 0), FRAME_TIMEOUT_MS);
      attached = attach(element, playUrl(play.url), null, () => end(false));
      void element.play().catch(() => {
        // 不让自动播放的浏览器：有第一帧就用第一帧。
        if (element.readyState >= 2) end(true);
        else element.addEventListener("loadeddata", () => end(true), { once: true });
      });
    });
    return () => {
      stop();
      cancel();
    };
  }, [near, tile]);

  return (
    <div class="tile-frame" ref={box} data-stage={stage}>
      {stage !== "still" && (
        <div class="tile-cover-missing" aria-hidden="true">
          <KindIcon kind={tile.kind} />
        </div>
      )}
      <canvas ref={canvas} class={stage === "still" ? "tile-frame-pic is-on" : "tile-frame-pic"} />
      {stage !== "still" && stage !== "failed" && (
        <video
          ref={video}
          class={stage === "playing" ? "tile-frame-pic is-on" : "tile-frame-pic"}
          muted
          playsInline
          preload="auto"
          disablePictureInPicture
        />
      )}
    </div>
  );
}

// 同一时刻只预览一条。
let stopCurrentPreview: (() => void) | null = null;

interface Props {
  tile: TileData;
  href: string;
  onMenu: (tile: TileData, anchor: HTMLElement) => void;
}

const counts = new Map<number, number>();

function PageCount({ tile }: { tile: TileData }) {
  const label = useRef<HTMLSpanElement>(null);
  const [cached, setCount] = useState(() => counts.get(tile.id));
  const count = tile.page_count ?? cached;
  useEffect(() => {
    if (count || !label.current || tile.way !== "direct") return;
    const controller = new AbortController();
    let cancel: (() => void) | undefined;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry?.isIntersecting) {
        cancel?.();
        cancel = undefined;
        return;
      }
      // 与无封面预览共用并发限制，提前一屏补齐未知张数，只取数字。
      cancel = scheduleFrame((done) => {
        observer.disconnect();
        pageCount(tile.id, controller.signal).then(({ page_count }) => {
          if (controller.signal.aborted || !page_count) return;
          if (counts.size >= 500) counts.clear();
          counts.set(tile.id, page_count);
          setCount(page_count);
        }, () => undefined).finally(done);
      });
    }, { rootMargin: "700px 0px" });
    observer.observe(label.current.parentElement ?? label.current);
    return () => { observer.disconnect(); controller.abort(); cancel?.(); };
  }, [tile.id, tile.way, count]);
  return <span ref={label} class={count ? "badge-sep" : ""}>{count ? count + "P" : ""}</span>;
}

async function visitSource(tile: TileData, href: string) {
  // 点击时同步打开标签页，避免异步取地址后被浏览器拦截。
  // 电脑上用并排的小窗，不离开格子流。
  const tab = blankBeside() ?? window.open("about:blank", "_blank");
  if (!tab) { location.href = href; return; }
  tab.opener = null;
  tab.document.title = "正在打开源站";
  tab.document.body.textContent = "正在打开源站…";
  try {
    const item = await open(tile.id, "");
    if (tab.closed) return;
    const url = new URL(item.source_url ?? "");
    if (!["https:", "http:"].includes(url.protocol)) throw new Error();
    const link = tab.document.createElement("a");
    link.href = url.href;
    link.rel = "noreferrer noopener";
    tab.document.body.append(link);
    link.click();
  } catch {
    tab.close();
    location.href = href;
    toast("暂时获取不到源站地址");
    return;
  }
  trackVisit(tile);
}

function trackVisit(tile: TileData) {
  recordOpen(tile);
  addHistory(tile.id);
  if (!getSettings().incognito) sendEvents({ opens: [tile.id] });
}

export function Tile({ tile, href, onMenu }: Props) {
  const root = useRef<HTMLElement>(null);
  const video = useRef<HTMLVideoElement>(null);
  const [opening, setOpening] = useState(false);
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
  const destination = tile.way === "external" && tile.source_url;
  return (
    <article class="tile" data-kind={tile.kind} data-category={tile.category} ref={root} onMouseEnter={enter} onMouseLeave={leave}>
      <a class="tile-link" href={destination || href}
        target={destination ? "_blank" : undefined} rel={destination ? "noopener noreferrer" : undefined} aria-label={tile.title} aria-busy={opening}
        onClick={(event) => {
          if (tile.way !== "external") return;
          if (destination) { trackVisit(tile); openBeside(event); return; }
          event.preventDefault();
          if (opening) return;
          setOpening(true);
          void visitSource(tile, href).finally(() => setOpening(false));
        }}>
        <div class="tile-cover" style={{ aspectRatio: String(tileAspect(tile)) }}>
          {!tile.cover.url && tile.kind === "novel" ? (
            // 没有封面的小说：用书名做一张文字封面。
            <div class="tile-cover-text" aria-hidden="true">
              <span>{tile.title}</span>
            </div>
          ) : (coverFailed || !tile.cover.url) && previewable ? (
            // 没有封面的视频：用正片开头几秒当封面。
            <FrameCover tile={tile} />
          ) : coverFailed || !tile.cover.url ? (
            <div class="tile-cover-missing" aria-hidden="true">
              <KindIcon kind={tile.kind} />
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
            <KindIcon kind={tile.kind} />
            {tile.kind === "comic" && <PageCount tile={tile} />}
            {tile.kind !== "comic" && duration && <span class="badge-sep">{duration}</span>}
          </span>
          {tile.way === "external" && (
            <span class="badge badge-way">
              <Icon name="external" width="12" height="12" />
              {opening ? "正在打开…" : "去源站看"}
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
        {tile.way === "external" && tile.can_try !== false && (tile.kind === "video" || tile.kind === "voice") && (
          <a class="tile-try" href={href} aria-label={`尝试站内播放 ${tile.title}`}>站内试播</a>
        )}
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
