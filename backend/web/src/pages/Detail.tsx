import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";

import { ApiError, open, pages, playUrl, reportBroken, sendEvents, text } from "../api";
import { ImageArrows } from "../components/ImageArrows";
import { SourceFrame } from "../components/SourceFrame";
import { openBeside } from "../sourceWindow";
import { flipFavourite } from "../components/Grid";
import { Notice, Spinner } from "../components/Status";
import { type Route, closeItem, tabHref, useStorage } from "../hooks";
import { Icon } from "../icons";
import { KIND_LABELS, REGION_LABELS, SKIN_LABELS, categoryLabel, formatDuration } from "../labels";
import { recordEngaged, recordOpen } from "../profile";
import { addHistory, getSettings, isFavourite } from "../storage";
import type { ArticleBlock, Opened, PageList, TextChapter } from "../types";
import { useBoost } from "../useBoost";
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
      if (event.key === "Escape" && !event.defaultPrevented && !panel.current?.querySelector("dialog[open]")) closeItem(route);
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
            <section class={item.kind === "article" ? "detail-info article-footer" : "detail-info"}>
              {item.kind !== "article" && <>
                <h1>{item.title}</h1>
                <p class="detail-meta">
                  <span>{categoryLabel(item.category)}</span>
                  <span>{KIND_LABELS[item.kind]}</span>
                  {formatDuration(item.duration_seconds) && <span>{formatDuration(item.duration_seconds)}</span>}
                  {item.region && REGION_LABELS[item.region] && <span>{REGION_LABELS[item.region]}</span>}
                  {item.skin && SKIN_LABELS[item.skin] && <span>{SKIN_LABELS[item.skin]}</span>}
                  {item.authors.length > 0 && <span>{item.authors.slice(0, 3).join("、")}</span>}
                </p>
              </>}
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
                    <a class="chip is-tag" key={tag} href={tabHref("search", tag, item.kind === "article" ? "feed" : null)}>
                      {tag}
                    </a>
                  ))}
                </div>
              )}
              {item.description && <p class="detail-description">{item.description}</p>}
              {item.source_url && (
                <a class="button is-quiet" href={item.source_url} target="_blank" rel="noopener noreferrer" onClick={(event) => { markEngaged(); openBeside(event); }}>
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
  const frames = item.frames ?? (watch.way === "embed" ? [watch.url] : []);
  const [frame, setFrame] = useState(watch.way === "embed" ? 0 : -1);
  const tryFrame = frames.length > 0 && (
    <button class="button" type="button" onClick={() => setFrame(0)}>尝试站内播放</button>
  );
  if (frame >= 0 && frames[frame]) {
    return (
      <div class="stage">
        <SourceFrame src={frames[frame]} title={item.title} page={frames[frame] === item.source_url} mode={item.frame_mode} />
        <div class="frame-tools">
          <span>由源站提供播放，可能需要点击播放键</span>
          {frames.length > 1 && <button class="button" type="button" onClick={() => setFrame((frame + 1) % frames.length)}>切换页面</button>}
          {watch.way !== "embed" && <button class="button" type="button" onClick={() => setFrame(-1)}>返回</button>}
          {item.source_url && <a class="button" href={item.source_url} target="_blank" rel="noopener noreferrer" onClick={openBeside}>去源站看</a>}
        </div>
      </div>
    );
  }
  if (watch.way === "external") {
    return (
      <div class="stage">
        <div class="stage-external">
          {item.cover.url && <img src={item.cover.url} alt="" referrerpolicy="no-referrer" />}
          <div class="stage-external-panel">
            <p>{frames.length ? "可以尝试在这里打开源站播放器" : "这条内容暂时只能去源站看"}</p>
            {tryFrame}
            {watch.url ? (
              <a class="button is-primary" href={watch.url} target="_blank" rel="noopener noreferrer" onClick={(event) => { props.onEngaged(); openBeside(event); }}>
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
        <Notice title="暂时取不到播放地址" detail={watch.error} action={{ label: "重试", run: props.onReload }}>{tryFrame}</Notice>
      </div>
    );
  }
  if ("blocks" in watch) return <ArticleReader item={item} blocks={watch.blocks} truncated={watch.truncated} onEngaged={props.onEngaged} />;
  if ("text_url" in watch) {
    return <TextReader item={item} chapter={props.episode} onChapter={props.onEpisode} onEngaged={props.onEngaged} />;
  }
  if ("pages_url" in watch) return <Reader item={item} chapter={props.episode} onEngaged={props.onEngaged} />;
  if (watch.way === "embed") return null;
  return <Player item={item} watch={watch} tryFrame={tryFrame} onEngaged={props.onEngaged} onReload={props.onReload} />;
}

// 同一条作品只向后台报一次“播不了”，免得反复重取。
const reported = new Set<string>();

function Player(props: {
  item: Opened;
  tryFrame: import("preact").ComponentChildren;
  watch: { play_url: string; report_url: string; format: "file" | "hls" | null };
  onEngaged: () => void;
  onReload: () => void;
}) {
  const { item, watch } = props;
  const video = useRef<HTMLVideoElement>(null);
  const fast = useBoost(video, true);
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
    }, async () => (item.alternatives ?? []).map((line) => ({ ...line, url: playUrl(line.url) })));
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
        preload="auto"
        poster={item.cover.url || undefined}
        onTimeUpdate={onTime}
      />
      {fast && <span class="speed-hint">2× 快进</span>}
      {state === "repairing" && <Spinner label="正在重新取播放地址" />}
      {state === "failed" && (
        <Notice title="这条现在播不了" detail="源站的地址失效了，或者不让在这里直接播。">
          {props.tryFrame}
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
  const [selected, setSelected] = useState<number | null>(null);
  const viewed = useRef(new Set<number>());
  const select = (index: number) => {
    setSelected(index);
    viewed.current.add(index);
    if (list && viewed.current.size >= Math.min(6, list.pages.length)) props.onEngaged();
  };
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
    <div class="reader" aria-label={`共 ${list.pages.length} 张`}>
      {list.pages.map((page, index) => (
        <button key={index} class="reader-thumb" type="button" aria-label={`放大第 ${index + 1} 张`}
          onClick={() => select(index)}>
          <img class="reader-page" src={page.url} alt="" loading={index < 2 ? "eager" : "lazy"}
            decoding="async" referrerpolicy="no-referrer" />
          <span>{index + 1}</span>
        </button>
      ))}
      {selected !== null && (
        <Lightbox images={list.pages} index={selected} select={select} close={() => setSelected(null)} />
      )}
    </div>
  );
}

function ArticleImage({ block, index, onExpand }: {
  block: Extract<ArticleBlock, { type: "image" }>;
  index: number;
  onExpand: (index: number) => void;
}) {
  const [failed, setFailed] = useState(false);
  if (failed) return (
    <div class="article-image-error">
      <Icon name="comic" width="18" height="18" />
      <span>第 {index + 1} 张图片加载失败</span>
    </div>
  );
  return (
    <button type="button" aria-label={`放大插图 ${index + 1}`} onClick={() => onExpand(index)}>
      <img loading="lazy" src={block.url} alt={block.caption ?? ""} referrerpolicy="no-referrer"
        onError={() => setFailed(true)} />
    </button>
  );
}

function ArticleClip({ block, onEngaged }: {
  block: Extract<ArticleBlock, { type: "video" }>;
  onEngaged: () => void;
}) {
  const [started, setStarted] = useState(false);
  const [previewFailed, setPreviewFailed] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const video = useRef<HTMLVideoElement>(null);
  const [failed, setFailed] = useState(false);
  const fast = useBoost(video, started && !failed);
  useEffect(() => {
    const element = video.current;
    if (!element || failed) return;
    setWaiting(true);
    const stream = attach(element, playUrl(block.play_url), null, () => setFailed(true));
    void element.play().catch((error: unknown) => {
      if (error instanceof DOMException && error.name === "NotAllowedError") setWaiting(false);
    });
    return () => stream.detach();
  }, [block.play_url, started, failed]);
  if (failed) return <Notice title="浏览器无法直接播放这段视频" action={{ label: "重试", run: () => {
    void reportBroken(block.report_url).then(() => setFailed(false), () => setFailed(false));
  } }} />;
  if (!started) return (
    <button type="button" class="article-video-start" onClick={() => setStarted(true)}>
      {block.preview && !previewFailed && <img src={block.preview} alt="" loading="lazy"
        referrerpolicy="no-referrer" onError={() => setPreviewFailed(true)} />}
      <span><Icon name="play" filled width="18" height="18" /> 播放视频</span>
    </button>
  );
  return (
    <div class="article-clip">
      <video controls playsInline poster={previewFailed ? undefined : block.preview ?? undefined}
        preload="metadata" ref={video} onWaiting={() => setWaiting(true)}
        onCanPlay={() => setWaiting(false)} onPlaying={() => setWaiting(false)}
        onPause={() => setWaiting(false)} onPlay={(event) => {
        onEngaged();
        event.currentTarget.closest("article")?.querySelectorAll("video").forEach((other) => {
          if (other !== event.currentTarget) other.pause();
        });
      }} />
      {waiting && <span class="article-waiting" role="status">正在加载视频</span>}
      {fast && <span class="speed-hint">2× 快进</span>}
    </div>
  );
}

function ArticleReader({ item, blocks, truncated, onEngaged }: {
  item: Opened;
  blocks: ArticleBlock[];
  truncated?: boolean;
  onEngaged: () => void;
}) {
  const [selected, setSelected] = useState<number | null>(null);
  const images = blocks.filter((block) => block.type === "image");
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!end.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry?.isIntersecting) { onEngaged(); observer.disconnect(); }
    });
    observer.observe(end.current);
    return () => observer.disconnect();
  }, [item.id]);
  return (
    <article class="article-reader">
      <header>
        {item.authors.length > 0 && <div class="detail-meta"><span>{item.authors.join("、")}</span></div>}
        <h1>{item.title}</h1>
        <p>{item.subtitle}</p>
      </header>
      {blocks.map((block, index) => {
        if (block.type === "text") return <p key={index}>{block.text}</p>;
        if (block.type === "quote") return <blockquote key={index}>{block.text}</blockquote>;
        return (
          <figure key={index}>
            {block.type === "video" ? <ArticleClip block={block} onEngaged={onEngaged} /> :
              <ArticleImage block={block} index={images.indexOf(block)} onExpand={(imageIndex) => {
                onEngaged();
                setSelected(imageIndex);
              }} />}
            {block.caption && <figcaption>{block.caption}</figcaption>}
          </figure>
        );
      })}
      {truncated && <p class="muted">文章较长，此处仅展示开头部分。</p>}
      <div ref={end} />
      {selected !== null && <Lightbox images={images} index={selected} select={setSelected} close={() => setSelected(null)} />}
    </article>
  );
}

function Lightbox({ images, index, select, close }: {
  images: PageList["pages"];
  index: number;
  select: (index: number) => void;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  useLayoutEffect(() => {
    const element = dialog.current;
    if (!element) return;
    const scroller = element.closest<HTMLElement>(".detail-body");
    const previous = scroller?.style.overflow;
    if (scroller) scroller.style.overflow = "hidden";
    element.showModal();
    return () => {
      element.close();
      if (scroller) scroller.style.overflow = previous ?? "";
    };
  }, []);
  const move = (next: number) => {
    if (next < 0 || next >= images.length) return;
    setFailed(false);
    select(next);
  };
  return (
    <dialog ref={dialog} class="lightbox" aria-label="查看大图"
      onCancel={(event) => { event.preventDefault(); close(); }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          close();
        } else if (event.key === "ArrowLeft") move(index - 1);
        else if (event.key === "ArrowRight") move(index + 1);
      }}>
      <button type="button" class="lightbox-image" aria-label="返回缩略图" onClick={close}>
        {!failed && <img key={index + ":" + retry} src={images[index]?.url}
          alt={`第 ${index + 1} 张`} referrerpolicy="no-referrer" onError={() => setFailed(true)} />}
      </button>
      {failed && <button type="button" class="button retry" onClick={() => {
        setRetry(retry + 1);
        setFailed(false);
      }}>加载失败，重试</button>}
      <span class="lightbox-count" aria-live="polite">{index + 1} / {images.length}</span>
      <button type="button" class="round-button lightbox-close" aria-label="关闭大图" onClick={close}>
        <Icon name="close" />
      </button>
      <ImageArrows index={index} total={images.length} move={move} />
    </dialog>
  );
}
