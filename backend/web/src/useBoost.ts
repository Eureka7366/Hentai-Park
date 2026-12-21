import { useEffect, useState } from "preact/hooks";

/** 长按画面临时倍速，保留原生控制条和上下滑动手势。 */
export function useBoost(video: { current: HTMLVideoElement | null }, active: boolean,
  surface?: { current: HTMLElement | null }, album = false) {
  const [fast, setFast] = useState(false);
  useEffect(() => {
    const media = album ? null : video.current;
    const target = surface?.current ?? media;
    if (!active || (!album && !media) || !target) return;
    let timer = 0;
    let pointer: PointerEvent | null = null;
    let previous: number | null = null;
    let suppress = false;
    const end = () => {
      clearTimeout(timer);
      pointer = null;
      if (previous !== null) {
        if (media) media.playbackRate = previous;
        previous = null;
        setFast(false);
      }
    };
    const down = (event: PointerEvent) => {
      if (!event.isPrimary || event.button !== 0) return;
      end();
      suppress = false;
      if (media?.paused || (media?.controls && event.clientY > media.getBoundingClientRect().bottom - 56)) return;
      pointer = event;
      timer = window.setTimeout(() => {
        if (media?.paused) return;
        previous = media?.playbackRate ?? 1;
        if (media) media.playbackRate = 2;
        suppress = true;
        setFast(true);
      }, 350);
    };
    const move = (event: PointerEvent) => {
      if (pointer && Math.hypot(event.clientX - pointer.clientX, event.clientY - pointer.clientY) > 12) end();
    };
    const click = (event: MouseEvent) => {
      if (suppress && event.detail) {
        event.preventDefault();
        event.stopImmediatePropagation();
        suppress = false;
      }
    };
    const menu = (event: Event) => { if (pointer || suppress) event.preventDefault(); };
    const listeners = new AbortController();
    const options = { capture: true, signal: listeners.signal };
    target.addEventListener("pointerdown", down, options);
    target.addEventListener("click", click, options);
    target.addEventListener("contextmenu", menu, options);
    window.addEventListener("pointermove", move, options);
    for (const name of ["pointerup", "pointercancel"]) window.addEventListener(name, end, options);
    window.addEventListener("blur", end, { signal: listeners.signal });
    media?.addEventListener("pause", end, options);
    document.addEventListener("visibilitychange", end, options);
    return () => { end(); listeners.abort(); };
  }, [active, video, surface, album]);
  return fast;
}
