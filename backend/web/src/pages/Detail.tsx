import { useEffect, useRef, useState } from "preact/hooks";

import { ApiError, open, pages, playUrl, reportBroken, sendEvents, text } from "../api";
import { flipFavourite } from "../components/Grid";
import { Notice, Spinner } from "../components/Status";
import { type Route, closeItem, tabHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { KIND_LABELS, REGION_LABELS, SKIN_LABELS, categoryLabel, formatDuration } from "../labels";
import { recordEngaged, recordOpen } from "../profile";
import { addHistory, getSettings, isFavourite } from "../storage";
import type { Opened, PageList, TextChapter } from "../types";
import { attach } from "../video";

/** 作品详情：盖在列表上面。能直接播就直接播，不能就嵌源站播放器，再不行给去源站的链接。 */
export function Detail({ id, route }: { id: number; route: Route }) {
  useStorage();
  const [episode, setEpisode] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [item, setItem] = useState<Opened | null>(null);
  const [error, setError] = useState<string | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const counted = useRef(false);
  const engaged = useRef(false);

  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    open(id, episode, controller.signal).then(
      (value) => {
        setItem(value);
        if (!counted.current) {
          counted.current = true;
          recordOpen(value);
          addHistory(value.id);
          if (!getSettings().incognito) sendEvents({ opens: [value.id] });
        }
      },
      (reason: unknown) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setError(
          reason instanceof ApiError
            ? reason.status === 404
              ? "这条内容已经下架，或者在这台设备上看不了。"
              : reason.message
            : "加载失败",
        );
      },
    );
    return () => controller.abort();
  }, [id, episode, attempt]);

  useEffect(() => {
    panel.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") closeItem(route);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const markEngaged = () => {
    if (engaged.current || !item) return;
    engaged.current = true;
    recordEngaged(item);
  };

  const favourite = item ? isFavourite(item.id) : false;
  return (
    <div class="detail" role="dialog" aria-modal="true" aria-label={item?.title ?? "作品详情"} tabIndex={-1} ref={panel}>
      <header class="detail-bar">
        <button type="button" class="icon-button" aria-label="返回" onClick={() => closeItem(route)}>
          <Icon name="back" />
        </button>
        <p class="detail-bar-title">{item?.title ?? ""}</p>
        {item && (
          <button
            type="button"
            class="icon-button"
            aria-pressed={favourite}
            aria-label={favourite ? "取消收藏" : "收藏"}
            onClick={() => flipFavourite(item)}
          >
            <Icon name="heart" filled={favourite} />
          </button>
        )}
      </header>
      <div class="detail-body">
        {!item && !error && <Spinner />}
        {error && <Notice title="打不开这条内容" detail={error} action={{ label: "重试", run: () => setAttempt((n) => n + 1) }} />}
        {item && !error && (
          <>
            <Stage
              key={`${item.id}:${episode}:${attempt}`}
              item={item}
              episode={episode}
              onEpisode={setEpisode}
              onEngaged={markEngaged}
              onReload={() => setAttempt((n) => n + 1)}
            />
            <section class="detail-info">
              <h1>{item.title}</h1>
              <p class="detail-meta">
                <span>{categoryLabel(item.category)}</span>
                <span>{KIND_LABELS[item.kind]}</span>
                {formatDuration(item.duration_seconds) && <span>{formatDuration(item.duration_seconds)}</span>}
                {item.region && REGION_LABELS[item.region] && <span>{REGION_LABELS[item.region]}</span>}
                {item.skin && SKIN_LABELS[item.skin] && <span>{SKIN_LABELS[item.skin]}</span>}
                {item.authors.length > 0 && <span>{item.authors.slice(0, 3).join("、")}</span>}
              </p>
              {item.episodes.length > 1 && (
                <nav class="chips is-wrap" aria-label="分集">
                  {item.episodes.map((entry, index) => (
                    <button
                      type="button"
                      class="chip"
                      key={entry.id}
                      aria-pressed={episode ? episode === entry.id : index === 0}
                      onClick={() => setEpisode(entry.id)}
                    >
                      {entry.title || (item.kind === "video" || item.kind === "voice" ? `第 ${index + 1} 集` : `第 ${index + 1} 章`)}
                    </button>
                  ))}
                </nav>
              )}
              {item.tags.length > 0 && (
                <div class="chips is-wrap" aria-label="标签">
                  {item.tags.map((tag) => (
                    <a class="chip is-tag" key={tag} href={tabHref("search", tag)}>
                      {tag}
                    </a>
                  ))}
                </div>
              )}
              {item.description && <p class="detail-description">{item.description}</p>}
              {item.source_url && (
                <a class="button is-quiet" href={item.source_url} target="_blank" rel="noopener noreferrer" onClick={markEngaged}>
                  <Icon name="external" width="16" height="16" />
                  去源站看
                </a>
              )}
            </section>
          </>
        )}
      </div>
    </div>
  );
}

function Stage(props: {
  item: Opened;
  episode: string;
  onEpisode: (id: string) => void;
  onEngaged: () => void;
  onReload: () => void;
}) {
  const { item } = props;
  const watch = item.watch;
  if (watch.way === "embed") {
    return (
      <div class="stage">
        <iframe
          class="stage-frame"
          src={watch.url}
          title={item.title}
          referrerpolicy="no-referrer"
          sandbox="allow-scripts allow-same-origin allow-presentation"
          allow="fullscreen; encrypted-media; picture-in-picture"
          allowFullScreen
          loading="eager"
        />
        <p class="stage-note">这里嵌的是源站自己的播放器，内容由你的浏览器直接向源站取。</p>
      </div>
    );
  }
  if (watch.way === "external") {
    return (
      <div class="stage">
        <div class="stage-external">
          {item.cover.url && <img src={item.cover.url} alt="" referrerpolicy="no-referrer" />}
          <div class="stage-external-panel">
            <p>这条内容在这里播不了。</p>
            {watch.url ? (
              <a class="button is-primary" href={watch.url} target="_blank" rel="noopener noreferrer" onClick={props.onEngaged}>
                <Icon name="external" width="16" height="16" />
                去源站看
              </a>
            ) : (
              <p class="stage-note">暂时也没有源站的链接。</p>
            )}
          </div>
        </div>
      </div>
    );
  }
  if ("error" in watch) {
    return (
      <div class="stage">
        <Notice title="暂时取不到播放地址" detail={watch.error} action={{ label: "重试", run: props.onReload }} />
      </div>
    );
  }
  if ("text_url" in watch) {
    return <TextReader item={item} chapter={props.episode} onChapter={props.onEpisode} onEngaged={props.onEngaged} />;
  }
  if ("pages_url" in watch) return <Reader item={item} chapter={props.episode} onEngaged={props.onEngaged} />;
  return <Player item={item} watch={watch} onEngaged={props.onEngaged} onReload={props.onReload} />;
}

// 同一条作品只向后台报一次“播不了”，免得反复重取。
const reported = new Set<string>();

function Player(props: {
  item: Opened;
  watch: { play_url: string; report_url: string; format: "file" | "hls" | null };
  onEngaged: () => void;
  onReload: () => void;
}) {
  const { item, watch } = props;
  const video = useRef<HTMLVideoElement>(null);
  const [state, setState] = useState<"ok" | "repairing" | "failed">("ok");

  useEffect(() => {
    const element = video.current;
    if (!element) return;
    const attached = attach(element, playUrl(watch.play_url), watch.format, () => {
      if (reported.has(watch.report_url)) {
        setState("failed");
        return;
      }
      reported.add(watch.report_url);
      setState("repairing");
      // 让后台向源站重新取一次地址，然后再试。
      reportBroken(watch.report_url).then(props.onReload, () => setState("failed"));
    });
    return () => attached.detach();
  }, [watch.play_url]);

  const onTime = () => {
    const element = video.current;
    if (!element) return;
    const duration = Number.isFinite(element.duration) ? element.duration : 0;
    if (element.currentTime >= 30 || (duration > 0 && element.currentTime >= duration / 2)) props.onEngaged();
  };

  return (
    <div class="stage">
      <video
        ref={video}
        class={state === "ok" ? "stage-video" : "stage-video is-hidden"}
        controls
        playsInline
        autoPlay
        preload="metadata"
        poster={item.cover.url || undefined}
        onTimeUpdate={onTime}
      />
      {state === "repairing" && <Spinner label="正在重新取播放地址" />}
      {state === "failed" && (
        <Notice title="这条现在播不了" detail="源站的地址失效了，或者不让在这里直接播。">
          {item.source_url && (
            <a class="button" href={item.source_url} target="_blank" rel="noopener noreferrer">
              去源站看
            </a>
          )}
        </Notice>
      )}
    </div>
  );
}

/** 小说阅读：一章正文，上下章切换。读到中段算看进去了。 */
function TextReader(props: { item: Opened; chapter: string; onChapter: (id: string) => void; onEngaged: () => void }) {
  const { item } = props;
  const [chapter, setChapter] = useState<TextChapter | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const middle = useRef<HTMLParagraphElement>(null);

  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    text(item.id, props.chapter, controller.signal).then(setChapter, (reason: unknown) => {
      if (reason instanceof DOMException && reason.name === "AbortError") return;
      setError(
        reason instanceof ApiError
          ? reason.status === 404
            ? "这一章不能在这里显示。"
            : reason.message
          : "加载失败",
      );
    });
    return () => controller.abort();
  }, [item.id, props.chapter, attempt]);

  useEffect(() => {
    if (!middle.current) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        props.onEngaged();
        observer.disconnect();
      }
    });
    observer.observe(middle.current);
    return () => observer.disconnect();
  }, [chapter]);

  if (error) {
    return (
      <div class="text-reader">
        <Notice title="正文取不到" detail={error} action={{ label: "重试", run: () => setAttempt((n) => n + 1) }}>
          {item.source_url && (
            <a class="button" href={item.source_url} target="_blank" rel="noopener noreferrer">
              去源站看
            </a>
          )}
        </Notice>
      </div>
    );
  }
  if (!chapter) {
    return (
      <div class="text-reader">
        <Spinner />
      </div>
    );
  }
  const index = Math.max(
    0,
    item.episodes.findIndex((entry) => entry.id === chapter.chapter),
  );
  const previous = item.episodes[index - 1];
  const next = item.episodes[index + 1];
  const heading = chapter.title || item.episodes[index]?.title || "";
  const half = Math.floor(chapter.paragraphs.length / 2);
  return (
    <article class="text-reader" lang={item.language || undefined}>
      {heading && heading !== item.title && <h2 class="text-reader-title">{heading}</h2>}
      {chapter.paragraphs.map((paragraph, at) => (
        <p key={at} ref={at === half ? middle : undefined}>
          {paragraph}
        </p>
      ))}
      {chapter.truncated && (
        <p class="text-reader-note">
          这一章太长，这里只收了前面的部分。
          {item.source_url && (
            <a href={item.source_url} target="_blank" rel="noopener noreferrer">
              去源站看全文
            </a>
          )}
        </p>
      )}
      {(previous || next) && (
        <nav class="text-reader-nav" aria-label="章节">
          <button type="button" class="button" disabled={!previous} onClick={() => previous && props.onChapter(previous.id)}>
            上一章
          </button>
          <span>
            {index + 1} / {item.episodes.length}
          </span>
          <button type="button" class="button is-primary" disabled={!next} onClick={() => next && props.onChapter(next.id)}>
            下一章
          </button>
        </nav>
      )}
    </article>
  );
}

function Reader(props: { item: Opened; chapter: string; onEngaged: () => void }) {
  const [list, setList] = useState<PageList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    pages(props.item.id, props.chapter, controller.signal).then(setList, (reason: unknown) => {
      if (reason instanceof DOMException && reason.name === "AbortError") return;
      setError(
        reason instanceof ApiError
          ? reason.code === "not_displayable"
            ? "这部作品的图片需要源站处理后才能看，这里显示不了。"
            : reason.message
          : "加载失败",
      );
    });
    return () => controller.abort();
  }, [props.item.id, props.chapter, attempt]);

  if (error) {
    return (
      <div class="stage">
        <Notice title="图片列表取不到" detail={error} action={{ label: "重试", run: () => setAttempt((n) => n + 1) }}>
          {props.item.source_url && (
            <a class="button" href={props.item.source_url} target="_blank" rel="noopener noreferrer">
              去源站看
            </a>
          )}
        </Notice>
      </div>
    );
  }
  if (!list) {
    return (
      <div class="stage">
        <Spinner />
      </div>
    );
  }
  if (list.pages.length === 0) {
    return (
      <div class="stage">
        <Notice title="这一话没有图片" />
      </div>
    );
  }
  return (
    <div class="reader" aria-label={`共 ${list.pages.length} 页`}>
      {list.pages.map((page, index) => (
        <ReaderPage key={page.url} page={page} index={index} total={list.pages.length} onSeen={index === Math.min(5, list.pages.length - 1) ? props.onEngaged : undefined} />
      ))}
    </div>
  );
}

function ReaderPage(props: { page: PageList["pages"][number]; index: number; total: number; onSeen?: () => void }) {
  const { page } = props;
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const aspect = page.width && page.height ? page.width / page.height : null;
  if (failed) {
    return (
      <div class="reader-page is-failed" style={aspect ? { aspectRatio: String(aspect) } : undefined}>
        <p>
          第 {props.index + 1} / {props.total} 页没加载出来
        </p>
        <button
          type="button"
          class="button"
          onClick={() => {
            setFailed(false);
            setRetry((n) => n + 1);
          }}
        >
          重试
        </button>
      </div>
    );
  }
  return (
    <img
      key={retry}
      class="reader-page"
      src={page.url}
      alt={`第 ${props.index + 1} 页`}
      width={page.width}
      height={page.height}
      style={aspect ? { aspectRatio: String(aspect) } : undefined}
      loading={props.index < 2 ? "eager" : "lazy"}
      decoding="async"
      referrerpolicy="no-referrer"
      onLoad={props.onSeen}
      onError={() => setFailed(true)}
    />
  );
}
