// 本机存储：设置、收藏、历史。全部只在这个浏览器里，后台没有账号，也不存这些。

import type { Strength } from "./types";

function read<T>(key: string, fallback: T): T {
  try {
    const text = localStorage.getItem(key);
    return text === null ? fallback : { ...fallback, ...(JSON.parse(text) as object) };
  } catch {
    return fallback;
  }
}

function readList(key: string): number[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(value) ? value.filter((id): id is number => Number.isSafeInteger(id)) : [];
  } catch {
    return [];
  }
}

function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // 存储满了或被禁用：这次不记，功能照常。
  }
}

export interface Settings {
  /** 已确认年满 18 岁。 */
  adult: boolean;
  /** 已经走过（或跳过）首次的兴趣选择。 */
  onboarded: boolean;
  strength: Strength;
  orientation: "" | "portrait" | "landscape";
  /** 格子模式下鼠标悬停时预览。 */
  hoverPreview: boolean;
  /** 沉浸模式下自动播放。 */
  autoplay: boolean;
  /** 只看能在这里播的，不要“去源站看”。 */
  watchableOnly: boolean;
  /** 不想看的大分类。 */
  excluded: string[];
  /** 无痕浏览：不记历史，不影响推荐，不上报。 */
  incognito: boolean;
  theme: "system" | "light" | "dark";
  mode: "grid" | "swipe";
  /** 沉浸模式是否静音。 */
  muted: boolean;
}

const SETTINGS_KEY = "park.settings.v1";
const DEFAULTS: Settings = {
  adult: false,
  onboarded: false,
  strength: "standard",
  orientation: "",
  hoverPreview: true,
  autoplay: true,
  watchableOnly: false,
  excluded: [],
  incognito: false,
  theme: "system",
  mode: "grid",
  muted: true,
};

type Listener = () => void;
const listeners = new Set<Listener>();
let settings: Settings = read(SETTINGS_KEY, DEFAULTS);

export function getSettings(): Settings {
  return settings;
}

export function updateSettings(patch: Partial<Settings>): void {
  settings = { ...settings, ...patch };
  write(SETTINGS_KEY, settings);
  listeners.forEach((listener) => listener());
}

export function subscribe(listener: Listener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function notify(): void {
  listeners.forEach((listener) => listener());
}

const FAVOURITES_KEY = "park.favourites.v1";
const HISTORY_KEY = "park.history.v1";
const MAX_FAVOURITES = 2000;
const MAX_HISTORY = 500;

let favourites = readList(FAVOURITES_KEY);
let history = readList(HISTORY_KEY);

export function getFavourites(): number[] {
  return favourites;
}

export function isFavourite(id: number): boolean {
  return favourites.includes(id);
}

/** 切换收藏，返回切换后的状态。 */
export function toggleFavourite(id: number): boolean {
  const had = favourites.includes(id);
  favourites = had ? favourites.filter((other) => other !== id) : [id, ...favourites].slice(0, MAX_FAVOURITES);
  write(FAVOURITES_KEY, favourites);
  notify();
  return !had;
}

export function getHistory(): number[] {
  return history;
}

export function addHistory(id: number): void {
  if (settings.incognito) return;
  history = [id, ...history.filter((other) => other !== id)].slice(0, MAX_HISTORY);
  write(HISTORY_KEY, history);
  notify();
}

export function clearHistory(): void {
  history = [];
  write(HISTORY_KEY, history);
  notify();
}
