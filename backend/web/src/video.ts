// 媒体入口只返回重定向。清单、分片和文件都由用户浏览器自行读取。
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
  function begin(route: Route, library: boolean) {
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
    void import("hls.js").then(({ default: Hls }) => {
      if (generation !== current) return;
      if (!Hls.isSupported()) return fail();
      const player = new Hls({ maxBufferLength: 20, backBufferLength: 30 });
      destroy = () => player.destroy();
      player.on(Hls.Events.ERROR, (_event, data) => { if (data.fatal) fail(); });
      player.loadSource(route.url);
      player.attachMedia(video);
    }).catch(fail);
  }
  begin({ url, format }, format === "hls" && !native);
  return { detach: stop };
}
