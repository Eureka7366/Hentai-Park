// 图标：线条风格，跟随文字颜色。只用在按钮和标记里，都配有文字或无障碍名称。

import type { JSX } from "preact";

const PATHS = {
  all: "M10 4Q11.5 11 18 13Q11.5 14.5 10 22Q8.5 14.5 2 13Q8.5 11 10 4ZM18.5 2Q19 5 22 5.5Q19 6 18.5 9Q18 6 15 5.5Q18 5 18.5 2Z",
  video: "M6 4.5h12a4 4 0 0 1 4 4v7a4 4 0 0 1-4 4H6a4 4 0 0 1-4-4v-7a4 4 0 0 1 4-4ZM10 8.5l5.5 3.5-5.5 3.5Z",
  comic: "M5 4h14a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3ZM2 17l6-6a1 1 0 0 1 1.5 0l4.5 4.5 2-2a1 1 0 0 1 1.5 0L22 18M18.5 9a1.7 1.7 0 1 1-3.4 0 1.7 1.7 0 1 1 3.4 0Z",
  voice: "M3 13v-1a9 9 0 0 1 18 0v1M5 12h1a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2H5a3 3 0 0 1-3-3v-3a3 3 0 0 1 3-3Zm14 0h-1a2 2 0 0 0-2 2v5a2 2 0 0 0 2 2h1a3 3 0 0 0 3-3v-3a3 3 0 0 0-3-3Z",
  novel: "M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14",
  feed: "M12 3 2 15Q12 26 22 15ZM3.5 13.3Q12 21.7 20.5 13.3M12 9v.9M9 13v.7M15 13v.7",
  previous: "M15 5l-7 7 7 7",
  next: "M9 5l7 7-7 7",
  home: "M3 10 12 3l9 7v9a2 2 0 0 1-2 2h-4v-7H9v7H5a2 2 0 0 1-2-2Z",
  search: "M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0ZM16 16l5 5",
  heart: "M12 21C10 19.5 2 14 2 9a5.5 5.5 0 0 1 10-3 5.5 5.5 0 0 1 10 3c0 5-8 10.5-10 12Z",
  settings: "M3 7h4m6 0h8M3 17h8m6 0h4M13 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM17 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z",
  grid: [3, 14].flatMap((x) => [3, 14].map((y) =>
    `M${x + 1.5} ${y}h4q1.5 0 1.5 1.5v4q0 1.5-1.5 1.5h-4q-1.5 0-1.5-1.5v-4q0-1.5 1.5-1.5Z`
  )).join(""),
  swipe: "M7 2.5h10Q19 2.5 19 5v14q0 2.5-2 2.5H7Q5 21.5 5 19V5q0-2.5 2-2.5ZM10 9l5 3-5 3Z",
  back: "M20 12H4m7-7-7 7 7 7",
  close: "M5 5l14 14M19 5 5 19",
  more: "M5 12h.01M12 12h.01M19 12h.01",
  refresh: "M20 9a8.5 8.5 0 1 0 0 6M20 3v6h-6",
  external: "M14 3h7v7M21 3 11 13M9 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4",
  play: "M6 4q0-1 1-.5l13 8q1 .5 0 1l-13 8q-1 .5-1-.5Z",
  pause: "M8 5v14M16 5v14",
  volume: "M3 9h4l5-5v16l-5-5H3ZM16 9a5 5 0 0 1 0 6M19 6a9 9 0 0 1 0 12",
  mute: "M3 9h4l5-5v16l-5-5H3ZM16 10l5 5m0-5-5 5",
  hide: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM8 12h8",
  info: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 11v5m0-9v.2",
  history: "M3 10a9 9 0 1 1 1 7M3 4v6h6m3-3v5l4 2",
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
