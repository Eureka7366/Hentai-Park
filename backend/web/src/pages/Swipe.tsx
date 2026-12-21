import { useEffect, useRef, useState } from "preact/hooks";

import { SourceFrame } from "../components/SourceFrame";
import { open, pages, playUrl, sendEvents, text } from "../api";
import { flipFavourite } from "../components/Grid";
import { Notice, Spinner } from "../components/Status";
import { useFeed } from "../feed";
import { type Route, itemHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { KindIcon } from "../components/CategoryTabs";
import { ImageArrows } from "../components/ImageArrows";
import { recordDislike, recordEngaged, recordImpression, recordOpen } from "../profile";
import { addHistory, getSettings, isFavourite, updateSettings } from "../storage";
import { toast } from "../toast";
import type { PageList, Tile } from "../types";
import { useBoost } from "../useBoost";
import { attach } from "../video";

/** 沉浸模式：一屏一条，上下滑动切换。只展示可直接播放或阅读的内容。 */
export function Swipe({ route, category, active }: { route: Route; category: string | null; active: boolean }) {
  const feed = useFeed("swipe", category, active);
  const scroller = useRef<HTMLDivElement>(null);
  const [current, setCurrent] = useState(0);

  // 哪一条占了大半屏，哪一条就是当前这条。
  useEffect(() => {
    const root = scroller.current;
    if (!root) return;
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.intersectionRatio >= 0.6) setCurrent(Number((entry.target as HTMLElement).dataset.index));
        }
      },
      { root, threshold: 0.6 },
    );
    root.querySelectorAll(".slide").forEach((slide) => observer.observe(slide));
    return () => observer.disconnect();
  }, [feed.tiles.length, feed.ended]);

  useEffect(() => {
    if (feed.tiles.length > 0 && current >= feed.tiles.length - 3) feed.loadMore();
  }, [current, feed.tiles.length]);

  // 条件变了，列表清空：回到第一条。
  useEffect(() => {
    if (feed.tiles.length === 0) setCurrent(0);
  }, [feed.tiles.length]);

  const move = (step: number) => {
    const root = scroller.current;
    root?.scrollBy({ top: step * root.clientHeight, behavior: "smooth" });
  };

  if (feed.tiles.length === 0) {
    return (
      <div class="swipe-empty">
        {feed.loading && <Spinner />}
        {!feed.loading && feed.error && <Notice title="没能加载出来" detail={feed.error} action={{ label: "重试", run: feed.loadMore }} />}
        {!feed.loading && !feed.error && (
          <Notice
            title="暂时没有可直接浏览的内容"
            detail="可以换回格子看看其他内容。"
            action={{ label: "换回格子", run: () => updateSettings({ mode: "grid" }) }}
          />
        )}
      </div>
    );
  }

  return (
    <div
      class="swipe"
      ref={scroller}
      tabIndex={0}
      aria-label="沉浸模式，上下滑动切换"
      onKeyDown={(event) => {
        if (event.key === "ArrowDown" || event.key === "PageDown") {
          event.preventDefault();
          move(1);
        } else if (event.key === "ArrowUp" || event.key === "PageUp") {
          event.preventDefault();
          move(-1);
        }
      }}
    >
      {feed.tiles.map((tile, index) => (
        <Slide
          key={tile.id}
          tile={tile}
          index={index}
          playing={active && index === current}
          onNext={() => move(1)}
          href={itemHref(tile.id, route)}
          onDismiss={() => {
            recordDislike(tile);
            toast("好的，会少推荐这类内容");
            move(1);
          }}
        />
      ))}
      {feed.ended && (
        <div class="slide slide-end" data-index={feed.tiles.length}>
          <Notice title="没有更多了" action={{ label: "换一批", run: feed.refresh }} />
        </div>
      )}
    </div>
  );
}

function Slide(props: { tile: Tile; index: number; playing: boolean; onNext: () => void; href: string; onDismiss: () => void }) {
  const { tile, playing } = props;
  const settings = useStorage();
  const video = useRef<HTMLVideoElement>(null);
  const [paused, setPaused] = useState(false);
  const [started, setStarted] = useState(false);
  const [failed, setFailed] = useState(false);
  const [progress, setProgress] = useState(0);
  const album = tile.kind === "comic";
  const novel = tile.kind === "novel";
  const audio = tile.kind === "voice";
  const article = tile.kind === "article";
  const embedded = tile.way === "embed";
  const [frame, setFrame] = useState("");
  const [frameMode, setFrameMode] = useState<"strict" | "relaxed">("strict");
  const playable = !embedded && (audio || tile.kind === "video");
  const [excerpt, setExcerpt] = useState("");
  const [images, setImages] = useState<PageList["pages"]>([]);
  const [page, setPage] = useState(0);
  const [ready, setReady] = useState(false);
  const [fallbackMuted, setFallbackMuted] = useState(false);
  const muted = settings.muted || fallbackMuted;
  const surface = useRef<HTMLButtonElement>(null);
  const fast = useBoost(video, playing && (playable || (album && !paused && images.length > 1)), surface, album);
  const remaining = useRef(3000);
  const wantsPlay = useRef(false);
  const touch = useRef(0);
  const dragging = useRef(false);
  const turn = (index: number) => {
    if (!images.length) return;
    const next = (index + images.length) % images.length;
    if (next === page) return;
    setReady(false);
    setFailed(false);
    setPage(next);
  };
  useEffect(() => { remaining.current = 3000; }, [playing, page]);

  useEffect(() => {
    if (!playing || paused || !ready || images.length < 2) return;
    // 切换倍速时只调整本张剩余时间，松手不会把倒计时重置。
    const start = performance.now();
    const rate = fast ? 2 : 1;
    const timer = window.setTimeout(() => turn(page + 1), remaining.current / rate);
    return () => {
      clearTimeout(timer);
      remaining.current = Math.max(0, remaining.current - (performance.now() - start) * rate);
    };
  }, [playing, paused, ready, images, page, fast]);

  useEffect(() => {
    if (!playing || !album) return;
    const steps = surface.current?.parentElement?.querySelector(".album-steps");
    if (steps && steps.scrollWidth > steps.clientWidth) {
      steps.scrollLeft = (page + 0.5) * steps.scrollWidth / images.length - steps.clientWidth / 2;
    }
  }, [playing, album, page, images]);

  useEffect(() => {
    if (!playing || !album || !paused) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      turn(page + (event.key === "ArrowLeft" ? -1 : 1));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [playing, album, paused, page, images]);

  const start = async (element: HTMLVideoElement) => {
    if (!wantsPlay.current || video.current !== element) return;
    try {
      await element.play();
    } catch (error) {
      if (video.current !== element || !wantsPlay.current) return;
      if (error instanceof DOMException && error.name === "NotAllowedError") {
        if (!element.muted) {
          element.muted = true;
          setFallbackMuted(true);
          return void start(element);
        }
        setPaused(true);
      }
    }
  };
  const counted = useRef({ opened: false, engaged: false });

  useEffect(() => {
    if (!playing) return;
    recordImpression(tile);
    setFailed(false);
    setStarted(false);
    wantsPlay.current = getSettings().autoplay;
    setPaused(!wantsPlay.current);
    if (article) return;
    if (embedded) {
      const controller = new AbortController();
      open(tile.id, "", controller.signal).then(({ watch, frame_mode }) => {
        if (controller.signal.aborted) return;
        setFrameMode(frame_mode ?? "strict");
        if (watch.way === "embed") setFrame(watch.url);
        else setFailed(true);
      }, () => { if (!controller.signal.aborted) setFailed(true); });
      return () => { controller.abort(); setFrame(""); };
    }
    if (novel) {
      const controller = new AbortController();
      setExcerpt("");
      text(tile.id, "", controller.signal).then((chapter) => {
        if (!controller.signal.aborted) setExcerpt(chapter.paragraphs.slice(0, 8).join("\n").slice(0, 800));
      }, () => { if (!controller.signal.aborted) setFailed(true); });
      return () => controller.abort();
    }
    if (album) {
      const controller = new AbortController();
      setPage(0);
      setReady(false);
      pages(tile.id, "", controller.signal).then((result) => {
        if (controller.signal.aborted) return;
        setImages(result.pages);
        setFailed(!result.pages.length);
      }, () => { if (!controller.signal.aborted) setFailed(true); });
      return () => { controller.abort(); setImages([]); };
    }
    const element = video.current;
    if (!element || !tile.play) return;
    setFallbackMuted(false);
    element.muted = getSettings().muted;
    const controller = new AbortController();
    const attached = attach(element, playUrl(tile.play.url), null, () => setFailed(true), async () => {
      const info = await open(tile.id, "", controller.signal);
      return (info.alternatives ?? []).map((line) => ({ ...line, url: playUrl(line.url) }));
    });
    void start(element);
    return () => {
      wantsPlay.current = false;
      controller.abort();
      attached.detach();
      watched.current.last = 0;
      dragging.current = false;
      setProgress(0);
    };
  }, [playing, tile]);

  // 按实际播放的时间算，不看进度：短片是循环播的，进度会回到开头。
  const watched = useRef({ seconds: 0, last: 0 });
  const onTime = () => {
    const element = video.current;
    if (!element) return;
    const duration = Number.isFinite(element.duration) ? element.duration : 0;
    if (!dragging.current) setProgress(duration > 0 ? element.currentTime / duration : 0);
    const now = performance.now();
    const clock = watched.current;
    if (clock.last > 0 && !element.paused) clock.seconds += Math.min(1, (now - clock.last) / 1000);
    clock.last = now;
    markWatched(clock.seconds, duration);
  };
  const markWatched = (seconds: number, duration: number) => {
    // 停下来看了几秒，才算打开过；一划而过的不算。
    if (!counted.current.opened && seconds >= 4) {
      counted.current.opened = true;
      recordOpen(tile);
      addHistory(tile.id);
      if (!getSettings().incognito) sendEvents({ opens: [tile.id] });
    }
    if (!counted.current.engaged && seconds >= Math.min(30, Math.max(8, duration * 0.8))) {
      counted.current.engaged = true;
      recordEngaged(tile);
    }
  };

  useEffect(() => {
    if (!playing || !album || !ready || paused) return;
    // 多张图累计观看时间沿用视频的反馈规则。
    const timer = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      watched.current.seconds += 0.5;
      markWatched(watched.current.seconds, images.length * 3);
    }, 500);
    return () => clearInterval(timer);
  }, [playing, album, ready, paused, images]);

  const toggle = () => {
    if (album) return setPaused(!paused);
    const element = video.current;
    if (!element) return;
    wantsPlay.current = element.paused;
    if (element.paused) void start(element);
    else element.pause();
  };

  const favourite = isFavourite(tile.id);
  return (
    <section class={embedded ? "slide is-embedded" : album && paused ? "slide album-paused" : "slide"} data-kind={tile.kind} data-index={props.index} aria-label={tile.title}>
      {tile.cover.url && <>
        <img class="slide-backdrop" src={tile.cover.url} alt="" referrerpolicy="no-referrer" loading="lazy" aria-hidden="true" />
        <img class={playing && started && !audio ? "slide-poster is-hidden" : "slide-poster"} src={tile.cover.url} alt="" referrerpolicy="no-referrer" loading="lazy" />
      </>}
      {novel && (
        <a class="slide-excerpt" href={props.href}>
          <strong>{tile.title}</strong>
          <p>{excerpt}</p>
          <span>阅读全文</span>
        </a>
      )}
      {playing && album && images[page] && (
        <img class="slide-poster" key={page} src={images[page].url} referrerpolicy="no-referrer"
          alt={`第 ${page + 1} 张，共 ${images.length} 张`}
          onLoad={() => { setReady(true); setStarted(true); }}
          onError={() => setFailed(true)} />
      )}
      {playing && playable && (
        <video
          ref={video}
          class={audio ? "slide-audio" : "slide-video"}
          playsInline
          loop
          muted={muted}
          onCanPlay={(event) => { if (event.currentTarget.paused) void start(event.currentTarget); }}
          preload="auto"
          onPlaying={() => {
            setStarted(true);
            setPaused(false);
          }}
          onPause={() => {
            watched.current.last = 0;
            setPaused(true);
          }}
          onTimeUpdate={onTime}
        />
      )}
      {playing && embedded && frame && <SourceFrame src={frame} title={tile.title} mode={frameMode} />}
      {fast && <span class="speed-hint">2× 快进</span>}
      {article && <a class="article-surface" href={props.href} aria-label="打开全文" />}
      {!embedded && !novel && !article && <button ref={surface} type="button" class="slide-surface"
        onTouchStart={(event) => { touch.current = event.touches[0]?.clientX ?? 0; }}
        onTouchEnd={(event) => {
          const dx = (event.changedTouches[0]?.clientX ?? touch.current) - touch.current;
          if (album && Math.abs(dx) > 40) {
            event.preventDefault();
            turn(page + (dx < 0 ? 1 : -1));
          }
        }} aria-label={paused ? "播放" : "暂停"} onClick={toggle}>
        {playing && paused && !album && !failed && (
          <span class="slide-play">
            <Icon name="play" filled width="34" height="34" />
          </span>
        )}
      </button>}
      {playing && album && paused && (
        <ImageArrows index={page} total={images.length} move={turn} loop />
      )}
      {playing && failed && (
        <div class="slide-failed">
          <p>这条现在播不了</p>
          <a class="button" href={props.href}>
            查看详情
          </a>
        </div>
      )}
      <div class="slide-info">
        <span class="badge badge-kind"><KindIcon kind={tile.kind} />
        </span>
        <h2>
          <a href={props.href}>{tile.title}</a>
        </h2>
        {article && <>
          <p class="article-teaser">{tile.subtitle}</p>
          <a class="article-read" href={props.href}>阅读全文 <Icon name="back" width="16" height="16" /></a>
        </>}
        {tile.tags.length > 0 && <p class="slide-tags">{tile.tags.slice(0, 4).join(" · ")}</p>}
      </div>
      <div class="slide-actions">
        {embedded && <button type="button" class="round-button" onClick={props.onNext} aria-label="下一条">↓</button>}
        <button type="button" class="round-button" aria-pressed={favourite} aria-label={favourite ? "取消收藏" : "收藏"} onClick={() => flipFavourite(tile)}>
          <Icon name="heart" filled={favourite} />
        </button>
        {playing && album && !failed && (
          <button type="button" class="round-button album-toggle" aria-label={paused ? "继续自动翻页" : "暂停自动翻页"} onClick={toggle}>
            <Icon name={paused ? "play" : "pause"} filled={paused} width="18" height="18" />
          </button>
        )}
        {playable && <button
          type="button"
          class="round-button"
          aria-label={muted ? "打开声音" : "静音"}
          onClick={() => { setFallbackMuted(false); updateSettings({ muted: !muted }); }}
        >
          <Icon name={muted ? "mute" : "volume"} />
        </button>}
        <button type="button" class="round-button" aria-label="不感兴趣" onClick={props.onDismiss}>
          <Icon name="hide" />
        </button>
        <a class="round-button" href={props.href} aria-label="查看详情">
          <Icon name="info" />
        </a>
      </div>
      {playing && album && images.length > 0 && (
        <div class="album-progress">
          <div class="album-steps">
            {images.map((_, index) => (
              <button type="button" key={index} aria-label={`第 ${index + 1} 张`}
                aria-current={index === page ? "step" : undefined}
                onClick={() => turn(index)} />
            ))}
          </div>
          <span>{page + 1}/{images.length}</span>
        </div>
      )}
      {playing && playable && (
        <input class="slide-progress" type="range" min="0" max="1" step="0.001"
          aria-label="播放进度" value={progress} style={{ "--played": `${progress * 100}%` }}
          onPointerDown={() => { dragging.current = true; }}
          onPointerUp={() => { dragging.current = false; }}
          onPointerCancel={() => { dragging.current = false; }}
          onLostPointerCapture={() => { dragging.current = false; }}
          onKeyDown={(event) => event.stopPropagation()}
          onInput={(event) => {
            const element = video.current;
            if (!element || !Number.isFinite(element.duration)) return;
            setProgress(event.currentTarget.valueAsNumber);
            element.currentTime = element.duration * event.currentTarget.valueAsNumber;
          }} />
      )}
    </section>
  );
}
