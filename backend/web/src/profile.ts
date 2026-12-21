// 兴趣画像：只存在这个浏览器里，每次要推荐时带给后台。
//
// 记账规则和后台的推荐引擎（backend/src/recommend）配套：
//   a 喜欢了几次；b 没兴趣几次；f 看腻值（每看一条加 1，每 20 分钟减半）；n 展示次数。
// 展示了没点，只记一小份“没兴趣”（PASS_WEIGHT）：一个分类一直不点，会慢慢被边缘化；
// 之后偶尔出现一格试水，点开了它就回来。

import { getSettings } from "./storage";
import type { Strength, Tile } from "./types";

interface Counter {
  a: number;
  b: number;
  f: number;
  n: number;
}

interface Stored {
  version: 1;
  categories: Record<string, Counter>;
  regions: Record<string, Counter>;
  skins: Record<string, Counter>;
  kinds: Record<string, number>;
  tags: Record<string, number>;
  /** 看腻值上次衰减到哪个时刻（毫秒）。 */
  fatigueAt: number;
  /** 长期计数上次衰减到哪个时刻（毫秒）。 */
  decayedAt: number;
  /** 最近展示过的作品，新的在后。翻页时带给后台，避免重复。 */
  seen: number[];
}

const KEY = "park.profile.v1";
/** 展示了没点，记多少“没兴趣”。 */
export const PASS_WEIGHT = 0.2;
const FATIGUE_HALF_LIFE_MS = 20 * 60 * 1000;
const WEEK_MS = 7 * 24 * 3600 * 1000;
/** 长期计数每周乘这个数：口味变了能跟上。 */
const WEEKLY_KEEP = 0.9;
const MAX_TAGS = 64;
const MAX_TAG_WEIGHT = 10;
const MAX_SEEN = 600;

function empty(): Stored {
  const now = Date.now();
  return { version: 1, categories: {}, regions: {}, skins: {}, kinds: {}, tags: {}, fatigueAt: now, decayedAt: now, seen: [] };
}

function load(): Stored {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? "null") as Stored | null;
    if (value && value.version === 1) return { ...empty(), ...value };
  } catch {
    // 坏了就从头开始。
  }
  return empty();
}

let state: Stored = load();
/** 本次会话里已经算过展示的作品：同一条滚回来不重复算。 */
const impressed = new Set<number>();
const listeners = new Set<() => void>();
let saveTimer: number | undefined;

function save(): void {
  listeners.forEach((listener) => listener());
  if (saveTimer !== undefined) return;
  saveTimer = window.setTimeout(() => {
    saveTimer = undefined;
    try {
      localStorage.setItem(KEY, JSON.stringify(state));
    } catch {
      // 存不下就只留在内存里。
    }
  }, 400);
}

export function subscribeProfile(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function counter(table: Record<string, Counter>, key: string): Counter {
  return (table[key] ??= { a: 0, b: 0, f: 0, n: 0 });
}

/** 把看腻值和长期计数衰减到现在。 */
function settle(): void {
  const now = Date.now();
  const elapsed = now - state.fatigueAt;
  if (elapsed > 30_000) {
    const keep = Math.pow(0.5, elapsed / FATIGUE_HALF_LIFE_MS);
    for (const table of [state.categories, state.regions, state.skins]) {
      for (const entry of Object.values(table)) entry.f = entry.f * keep < 0.01 ? 0 : entry.f * keep;
    }
    for (const kind of Object.keys(state.kinds)) {
      const value = (state.kinds[kind] ?? 0) * keep;
      state.kinds[kind] = value < 0.01 ? 0 : value;
    }
    state.fatigueAt = now;
  }
  const weeks = Math.floor((now - state.decayedAt) / WEEK_MS);
  if (weeks >= 1) {
    const keep = Math.pow(WEEKLY_KEEP, weeks);
    for (const table of [state.categories, state.regions, state.skins]) {
      for (const entry of Object.values(table)) {
        entry.a *= keep;
        entry.b *= keep;
        entry.n *= keep;
      }
    }
    for (const tag of Object.keys(state.tags)) {
      const value = (state.tags[tag] ?? 0) * keep;
      if (Math.abs(value) < 0.05) delete state.tags[tag];
      else state.tags[tag] = value;
    }
    state.decayedAt += weeks * WEEK_MS;
  }
}

// 保留原标签优先级；标题只补充缺失的兴趣词，不重复学习。
function nudgeItem(tile: Tile, amount: number): void {
  nudgeTags([...new Set([...tile.tags, ...(tile.title_tags ?? [])])], amount);
}

function nudgeTags(tags: string[], amount: number): void {
  for (const tag of tags.slice(0, 12)) {
    const value = (state.tags[tag] ?? 0) + amount;
    state.tags[tag] = Math.max(-MAX_TAG_WEIGHT, Math.min(MAX_TAG_WEIGHT, value));
  }
  const names = Object.keys(state.tags);
  if (names.length > MAX_TAGS * 2) {
    // 太多了：留下权重（不论正负）最大的那些。
    names
      .sort((x, y) => Math.abs(state.tags[y] ?? 0) - Math.abs(state.tags[x] ?? 0))
      .slice(MAX_TAGS)
      .forEach((tag) => delete state.tags[tag]);
  }
}

function recording(): boolean {
  return !getSettings().incognito;
}

/** 一条作品进入了视野。 */
export function recordImpression(tile: Tile): void {
  if (impressed.has(tile.id)) return;
  impressed.add(tile.id);
  // “见过”即使在无痕浏览里也要记在内存里，不然同一屏会反复出现。
  state.seen = [...state.seen.filter((id) => id !== tile.id), tile.id].slice(-MAX_SEEN);
  if (!recording()) return;
  settle();
  const category = counter(state.categories, tile.category);
  category.n += 1;
  category.b += PASS_WEIGHT;
  if (tile.region) {
    const region = counter(state.regions, tile.region);
    region.n += 1;
    region.b += PASS_WEIGHT / 2;
  }
  if (tile.skin) {
    const skin = counter(state.skins, tile.skin);
    skin.n += 1;
    skin.b += PASS_WEIGHT / 2;
  }
  save();
}

/** 用户打开了一条作品。 */
export function recordOpen(tile: Tile): void {
  if (!recording()) return;
  settle();
  const category = counter(state.categories, tile.category);
  // 展示时记的那一小份“没兴趣”退回去。
  if (impressed.has(tile.id)) category.b = Math.max(0, category.b - PASS_WEIGHT);
  // 试水的内容被点开，是口味变了的强信号。
  category.a += tile.why === "probe" ? 2 : 1;
  category.f += 1;
  state.kinds[tile.kind] = (state.kinds[tile.kind] ?? 0) + 1;
  if (tile.region) {
    const region = counter(state.regions, tile.region);
    region.a += 1;
    region.f += 1;
  }
  if (tile.skin) {
    const skin = counter(state.skins, tile.skin);
    skin.a += 1;
    skin.f += 1;
  }
  nudgeItem(tile, 0.5);
  save();
}

/** 看了相当长一段（视频看过半，或漫画翻到后面）。 */
export function recordEngaged(tile: Tile): void {
  if (!recording()) return;
  settle();
  counter(state.categories, tile.category).a += 0.5;
  nudgeItem(tile, 0.3);
  save();
}

export function recordFavourite(tile: Tile, on: boolean): void {
  if (!recording()) return;
  settle();
  const category = counter(state.categories, tile.category);
  category.a = Math.max(0, category.a + (on ? 2 : -2));
  nudgeItem(tile, on ? 1 : -1);
  save();
}

/** 用户点了“不感兴趣”。 */
export function recordDislike(tile: Tile): void {
  state.seen = [...state.seen.filter((id) => id !== tile.id), tile.id].slice(-MAX_SEEN);
  if (!recording()) return;
  settle();
  counter(state.categories, tile.category).b += 0.5;
  if (tile.region) counter(state.regions, tile.region).b += 0.5;
  if (tile.skin) counter(state.skins, tile.skin).b += 0.5;
  nudgeItem(tile, -1);
  save();
}

/** 首次进入时挑的兴趣标签。 */
export function seedTags(tags: string[]): void {
  nudgeTags(tags, 2);
  save();
}

export function resetProfile(): void {
  state = empty();
  impressed.clear();
  save();
}

export function seenIds(): number[] {
  return state.seen;
}

/** 发给后台的画像。 */
export function profilePayload(): {
  strength: Strength;
  categories: Record<string, Counter>;
  regions: Record<string, Counter>;
  skins: Record<string, Counter>;
  kinds: Record<string, number>;
  tags: Record<string, number>;
  orientation: string;
} {
  settle();
  const settings = getSettings();
  const tags = Object.entries(state.tags)
    .sort((x, y) => Math.abs(y[1]) - Math.abs(x[1]))
    .slice(0, MAX_TAGS);
  return {
    strength: settings.strength,
    categories: state.categories,
    regions: state.regions,
    skins: state.skins,
    kinds: state.kinds,
    tags: Object.fromEntries(tags),
    orientation: settings.orientation,
  };
}

export interface ProfileView {
  /** 喜欢过多少次：衡量画像攒了多少。 */
  liked: number;
  categories: { key: string; mean: number; liked: number; shown: number; marginal: boolean }[];
  likedTags: string[];
  dislikedTags: string[];
}

/** 给“系统眼里的你”看的摘要。判定边缘化的两个数与后台一致。 */
export function profileView(): ProfileView {
  settle();
  const categories = Object.entries(state.categories)
    .map(([key, entry]) => {
      const mean = (entry.a + 1) / (entry.a + entry.b + 2);
      return { key, mean, liked: entry.a, shown: entry.n, marginal: entry.n >= 30 && mean < 0.15 };
    })
    .sort((x, y) => y.mean - x.mean);
  const tags = Object.entries(state.tags).sort((x, y) => y[1] - x[1]);
  return {
    liked: categories.reduce((sum, entry) => sum + entry.liked, 0),
    categories,
    likedTags: tags.filter(([, weight]) => weight > 0.4).slice(0, 12).map(([tag]) => tag),
    dislikedTags: tags.filter(([, weight]) => weight < -0.4).slice(-8).map(([tag]) => tag).reverse(),
  };
}
