// 媒体入口只返回重定向。清单、分片和文件都由用户浏览器自行读取。
// “只差播放清单”的源给的是分片地址表：清单在浏览器里拼，见 assemble.ts。
import type { HlsConfig, Loader, LoaderCallbacks, LoaderConfiguration, LoaderStats, PlaylistLoaderContext } from "hls.js";
import { assemble, isSegmentTable } from "./assemble";

/** 一个不联网的清单加载器：播放器来要清单时，把已经拼好的文本给它。 */
function manifestLoader(manifest: string): NonNullable<HlsConfig["pLoader"]> {
  return class implements Loader<PlaylistLoaderContext> {
    context = null as unknown as PlaylistLoaderContext;
    stats: LoaderStats = {
      aborted: false, loaded: 0, retry: 0, total: 0, chunkCount: 0, bwEstimate: 0,
      loading: { start: 0, first: 0, end: 0 },
      parsing: { start: 0, end: 0 },
      buffering: { start: 0, first: 0, end: 0 },
    };
    destroy() { this.stats.aborted = true; }
    abort() { this.stats.aborted = true; }
    load(context: PlaylistLoaderContext, _config: LoaderConfiguration, callbacks: LoaderCallbacks<PlaylistLoaderContext>) {
      this.context = context;
      const now = performance.now();
      this.stats.loading = { start: now, first: now, end: now };
      this.stats.loaded = this.stats.total = manifest.length;
      queueMicrotask(() => {
        if (!this.stats.aborted) callbacks.onSuccess({ url: context.url, data: manifest }, this.stats, context, null);
      });
    }
  };
}

export type Detach = () => void;
export interface Attached { detach: Detach }
export interface Route { url: string; format: "file" | "hls" | null }
type Alternatives = () => Promise<Route[]>;

/** 原生播放、HLS 库和备用线路串行尝试。换页或切线路时销毁前一轮的全部监听。 */
export function attach(
  video: HTMLVideoElement,
  url: string,
  format: Route["format"],
  onFatal: () => void,
  alternatives?: Alternatives,
): Attached {
  let generation = 0;
  let cleanup: Detach = () => undefined;
  let more = alternatives;
  const queue: Route[] = [];
  const tried = new Set<string>();
  let position = 0;
  let resume = video.autoplay;
  let switching = false;
  const stop = () => {
    generation++;
    cleanup();
    cleanup = () => undefined;
    video.pause();
    video.removeAttribute("src");
    video.load();
  };
  const next = async () => {
    if (more) {
      const load = more;
      more = undefined;
      const pending = generation;
      const options = await load().catch(() => []);
      if (generation !== pending) return;
      queue.push(...options);
    }
    const route = queue.shift();
    if (route) begin(route, route.format === "hls" && !native);
    else onFatal();
  };
  const native = !!video.canPlayType("application/vnd.apple.mpegurl");
  function begin(route: Route, wantsLibrary: boolean) {
    const assembled = isSegmentTable(route.url);
    // 拼出来的清单只有一种播法，失败了直接换下一条线路。
    const library = wantsLibrary || assembled;
    const key = String(library) + route.url;
    if (tried.has(key)) return void next();
    tried.add(key);
    const current = ++generation;
    let timer = 0;
    let destroy: Detach = () => undefined;
    const fail = () => {
      if (current !== generation) return;
      switching = true;
      position = video.currentTime || position;
      resume = resume || !video.paused;
      stop();
      if (!library && route.format !== "file") begin(route, true);
      else void next();
    };
    const ready = () => {
      window.clearTimeout(timer);
      if (position > 0 && Number.isFinite(video.duration) && position < video.duration) {
        video.currentTime = position;
      }
      if ((switching || video.autoplay) && resume && video.paused) {
        void video.play().catch((error) => {
          if (current !== generation || error.name !== "NotAllowedError" || video.muted) return;
          video.muted = true;
          void video.play().catch(() => undefined);
        });
      }
    };
    const playing = () => { resume = true; };
    video.addEventListener("canplay", ready, { once: true });
    video.addEventListener("playing", playing);
    video.addEventListener("error", fail);
    if (alternatives && video.preload !== "metadata") timer = window.setTimeout(fail, 14500);
    cleanup = () => {
      window.clearTimeout(timer);
      video.removeEventListener("canplay", ready);
      video.removeEventListener("playing", playing);
      video.removeEventListener("error", fail);
      destroy();
    };
    if (!library) {
      video.src = route.url;
      return;
    }
    const abort = new AbortController();
    destroy = () => abort.abort();
    void Promise.all([
      import("hls.js"),
      assembled ? assemble(route.url, abort.signal) : Promise.resolve(null),
    ]).then(([{ default: Hls }, manifest]) => {
      if (generation !== current) return;
      // 拼出来的清单只能交给脚本播放器；没有媒体源扩展的浏览器在准入时就不会走到这里。
      if (!Hls.isSupported()) return fail();
      const player = new Hls({
        maxBufferLength: 20,
        backBufferLength: 30,
        // 清单文本直接交给播放器，不发任何请求；分片仍由播放器向源站取。
        ...(manifest === null ? {} : { pLoader: manifestLoader(manifest) }),
      });
      destroy = () => player.destroy();
      player.on(Hls.Events.ERROR, (_event, data) => { if (data.fatal) fail(); });
      player.loadSource(manifest === null ? route.url : new URL(route.url, location.href).href);
      player.attachMedia(video);
    }).catch(fail);
  }
  begin({ url, format }, format === "hls" && !native);
  return { detach: stop };
}
