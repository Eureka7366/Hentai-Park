// 界面上用的名称。

import type { Kind } from "./types";

/** 大分类的名称，和仓库里的叫法一致。 */
export const CATEGORY_LABELS: Record<string, string> = {
  feed: "吃瓜",
  gallery: "图库",
  illustration: "插画",
  doujin: "同人",
  anime: "动画",
  jav: "JAV",
  adult: "成人视频",
  shortvideo: "短视频",
  aiDrama: "AI 短剧",
  recording: "录播",
  asmr: "音声",
  novel: "小说",
};

export function categoryLabel(key: string): string {
  return CATEGORY_LABELS[key] ?? key;
}

export const KIND_LABELS: Record<Kind, string> = {
  article: "吃瓜",
  video: "视频",
  voice: "音频",
  comic: "图片",
  novel: "小说",
};

export const REGION_LABELS: Record<string, string> = {
  jp: "日本",
  cn: "华语",
  kr: "韩国",
  sea: "东南亚",
  western: "欧美",
  latin: "拉美",
  other: "其他地区",
};

export const SKIN_LABELS: Record<string, string> = {
  fair: "白皙",
  tan: "小麦色",
  dark: "深肤色",
};

export function formatDuration(seconds: number | null): string {
  if (!seconds || seconds <= 0) return "";
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const rest = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
}
