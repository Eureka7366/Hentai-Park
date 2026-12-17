// 把一条播放入口接到 <video> 上。
//
// 地址永远是后台的跳转入口（/media/play/…）：浏览器跟着跳转，直接向源站取内容。
// 分片视频（HLS）在 Safari 和多数手机浏览器上原生能播；其余浏览器按需加载 HLS 库，
// 由它在浏览器里向源站取清单和分片。

export type Detach = () => void;

export interface Attached {
  detach: Detach;
}

function nativeHls(video: HTMLVideoElement): boolean {
  return video.canPlayType("application/vnd.apple.mpegurl") !== "";
}

async function attachHls(video: HTMLVideoElement, url: string, onFatal: () => void): Promise<Detach> {
  const { default: Hls } = await import("hls.js");
  if (!Hls.isSupported()) {
    onFatal();
    return () => undefined;
  }
  const hls = new Hls({ maxBufferLength: 20, backBufferLength: 30 });
  hls.on(Hls.Events.ERROR, (_event, data) => {
    if (data.fatal) onFatal();
  });
  hls.loadSource(url);
  hls.attachMedia(video);
  return () => hls.destroy();
}

/**
 * 接上视频源。`format` 不知道时先按普通文件试，播不了再按分片视频试一次。
 * `onFatal` 在确实播不了时调用一次。
 */
export function attach(
  video: HTMLVideoElement,
  url: string,
  format: "file" | "hls" | null,
  onFatal: () => void,
): Attached {
  let detached = false;
  let cleanup: Detach = () => undefined;
  let failed = false;
  const fail = () => {
    if (!failed && !detached) {
      failed = true;
      onFatal();
    }
  };
  const useLibrary = () => {
    void attachHls(video, url, fail).then((detach) => {
      if (detached) detach();
      else cleanup = detach;
    }, fail);
  };
  if (format === "hls" && !nativeHls(video)) {
    useLibrary();
  } else {
    const onError = () => {
      video.removeEventListener("error", onError);
      // 不知道格式、原生又播不了：可能是分片视频。
      if (format === null && !nativeHls(video) && !detached) {
        video.removeAttribute("src");
        useLibrary();
      } else {
        fail();
      }
    };
    video.addEventListener("error", onError);
    video.src = url;
    cleanup = () => video.removeEventListener("error", onError);
  }
  return {
    detach: () => {
      detached = true;
      cleanup();
      video.pause();
      video.removeAttribute("src");
      video.load();
    },
  };
}
