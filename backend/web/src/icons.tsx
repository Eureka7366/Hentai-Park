// 图标：线条风格，跟随文字颜色。只用在按钮和标记里，都配有文字或无障碍名称。

import type { JSX } from "preact";

const PATHS = {
  home: "M4 11.5 12 4l8 7.5V20a1 1 0 0 1-1 1h-4v-6H9v6H5a1 1 0 0 1-1-1z",
  search: "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zm9 16-4.2-4.2",
  heart: "M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z",
  settings:
    "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zm8 3-.1-1.3 2-1.5-2-3.4-2.3.900a7 7 0 0 0-2.2-1.300L15 3h-4l-.400 2.400a7 7 0 0 0-2.2 1.300l-2.3-.900-2 3.4 2 1.500a7 7 0 0 0 0 2.600l-2 1.5 2 3.4 2.3-.900a7 7 0 0 0 2.2 1.300L11 21h4l.400-2.400a7 7 0 0 0 2.2-1.300l2.3.900 2-3.4-2-1.500z",
  grid: "M4 4h7v7H4zm9 0h7v7h-7zM4 13h7v7H4zm9 0h7v7h-7z",
  swipe: "M7 3h10a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zm5 5v8m-3-3 3 3 3-3",
  back: "M15 5l-7 7 7 7",
  close: "M6 6l12 12M18 6 6 18",
  more: "M6 12h.01M12 12h.01M18 12h.01",
  refresh: "M20 11a8 8 0 1 0-2.3 5.700M20 4v7h-7",
  external: "M14 4h6v6m0-6-9 9M10 6H5a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-5",
  play: "M8 5v14l11-7z",
  pause: "M8 5v14M16 5v14",
  volume: "M4 10v4h3l5 4V6l-5 4zm12-1a4 4 0 0 1 0 6m2.5-8.500a8 8 0 0 1 0 11",
  mute: "M4 10v4h3l5 4V6l-5 4zm12 0 4 4m0-4-4 4",
  hide: "M4 4l16 16M9.9 5.200A9 9 0 0 1 12 5c5 0 8.5 4.5 9.5 7a13 13 0 0 1-3 4M6.2 6.700A13 13 0 0 0 2.5 12c1 2.5 4.5 7 9.5 7a9 9 0 0 0 4-.900M10 10a3 3 0 0 0 4 4",
  info: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 8v5m0-8h.01",
  history: "M4 12a8 8 0 1 0 2.3-5.700M4 4v5h5m3-1v4l3 2",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, filled, ...rest }: { name: IconName; filled?: boolean } & JSX.SVGAttributes<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 24 24"
      width="22"
      height="22"
      fill={filled ? "currentColor" : "none"}
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      focusable="false"
      {...rest}
    >
      <path d={PATHS[name]} />
    </svg>
  );
}
