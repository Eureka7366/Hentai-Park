import { useEffect, useRef, useState } from "preact/hooks";

import { playUrl, sendEvents } from "../api";
import { flipFavourite } from "../components/Grid";
import { Notice, Spinner } from "../components/Status";
import { useFeed } from "../feed";
import { type Route, itemHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { categoryLabel } from "../labels";
import { recordDislike, recordEngaged, recordImpression, recordOpen } from "../profile";
import { addHistory, getSettings, isFavourite, updateSettings } from "../storage";
import { toast } from "../toast";
import type { Tile } from "../types";
import { attach } from "../video";

/** 沉浸模式：一屏一条，上下滑动切换。只有能直接播的视频。 */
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
          if (entry.isIntersecting) setCurrent(Number((entry.target as HTMLElement).dataset.index));
        }
      },
      { root, threshold: 0.6 },
    );
    root.querySelectorAll(".slide").forEach((slide) => observer.observe(slide));
    return () => observer.disconnect();
  }, [feed.tiles.length]);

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
            title="暂时没有能直接播的视频"
            detail="沉浸模式只放能在这里直接播的视频。可以换回格子看看别的内容。"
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

function Slide(props: { tile: Tile; index: number; playing: boolean; href: string; onDismiss: () => void }) {
  const { tile, playing } = props;
  const settings = useStorage();
  const video = useRef<HTMLVideoElement>(null);
  const [paused, setPaused] = useState(false);
  const [started, setStarted] = useState(false);
  const [failed, setFailed] = useState(false);
  const [progress, setProgress] = useState(0);
  const counted = useRef({ opened: false, engaged: false });

  useEffect(() => {
    if (!playing) return;
    recordImpression(tile);
    const element = video.current;
    if (!element || !tile.play) return;
    setFailed(false);
    setStarted(false);
    setPaused(!getSettings().autoplay);
    const attached = attach(element, playUrl(tile.play.url), null, () => setFailed(true));
    if (getSettings().autoplay) void element.play().catch(() => setPaused(true));
    return () => {
      attached.detach();
      watched.current.last = 0;
      setProgress(0);
    };
  }, [playing, tile]);

  // 按实际播放的时间算，不看进度：短片是循环播的，进度会回到开头。
  const watched = useRef({ seconds: 0, last: 0 });
  const onTime = () => {
    const element = video.current;
    if (!element) return;
    const duration = Number.isFinite(element.duration) ? element.duration : 0;
    setProgress(duration > 0 ? element.currentTime / duration : 0);
    const now = performance.now();
    const clock = watched.current;
    if (clock.last > 0 && !element.paused) clock.seconds += Math.min(1, (now - clock.last) / 1000);
    clock.last = now;
    // 停下来看了几秒，才算打开过；一划而过的不算。
    if (!counted.current.opened && clock.seconds >= 4) {
      counted.current.opened = true;
      recordOpen(tile);
      addHistory(tile.id);
      if (!getSettings().incognito) sendEvents({ opens: [tile.id] });
    }
    if (!counted.current.engaged && clock.seconds >= Math.min(30, Math.max(8, duration * 0.8))) {
      counted.current.engaged = true;
      recordEngaged(tile);
    }
  };

  const toggle = () => {
    const element = video.current;
    if (!element) return;
    if (element.paused) void element.play().catch(() => undefined);
    else element.pause();
  };

  const favourite = isFavourite(tile.id);
  return (
    <section class="slide" data-index={props.index} aria-label={tile.title}>
      <img class="slide-backdrop" src={tile.cover.url} alt="" referrerpolicy="no-referrer" loading="lazy" aria-hidden="true" />
      <img class={started ? "slide-poster is-hidden" : "slide-poster"} src={tile.cover.url} alt="" referrerpolicy="no-referrer" loading="lazy" />
      {playing && (
        <video
          ref={video}
          class="slide-video"
          playsInline
          loop
          muted={settings.muted}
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
      <button type="button" class="slide-surface" aria-label={paused ? "播放" : "暂停"} onClick={toggle}>
        {playing && paused && !failed && (
          <span class="slide-play">
            <Icon name="play" filled width="34" height="34" />
          </span>
        )}
      </button>
      {failed && (
        <div class="slide-failed">
          <p>这条现在播不了</p>
          <a class="button" href={props.href}>
            查看详情
          </a>
        </div>
      )}
      <div class="slide-info">
        <span class="badge badge-kind">{categoryLabel(tile.category)}</span>
        <h2>
          <a href={props.href}>{tile.title}</a>
        </h2>
        {tile.tags.length > 0 && <p class="slide-tags">{tile.tags.slice(0, 4).join(" · ")}</p>}
      </div>
      <div class="slide-actions">
        <button type="button" class="round-button" aria-pressed={favourite} aria-label={favourite ? "取消收藏" : "收藏"} onClick={() => flipFavourite(tile)}>
          <Icon name="heart" filled={favourite} />
        </button>
        <button
          type="button"
          class="round-button"
          aria-label={settings.muted ? "打开声音" : "静音"}
          onClick={() => updateSettings({ muted: !settings.muted })}
        >
          <Icon name={settings.muted ? "mute" : "volume"} />
        </button>
        <button type="button" class="round-button" aria-label="不感兴趣" onClick={props.onDismiss}>
          <Icon name="hide" />
        </button>
        <a class="round-button" href={props.href} aria-label="查看详情">
          <Icon name="info" />
        </a>
      </div>
      <div class="slide-progress" aria-hidden="true">
        <span style={{ transform: `scaleX(${progress})` }} />
      </div>
    </section>
  );
}
