// 后台接口的调用。所有请求都发给同一个来源；媒体内容不经过这里。

import type { Catalog, ClientClass, Opened, PageList, RecommendPage, Tile, TextChapter } from "./types";

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** 这台设备属于哪类浏览器。iPad 的“桌面版网站”会自称 Mac，要靠触摸点数区分。 */
export function detectClient(): ClientClass {
  const agent = navigator.userAgent;
  if (/iPhone|iPad|iPod/.test(agent) || (/Macintosh/.test(agent) && navigator.maxTouchPoints > 1)) {
    return "ios";
  }
  return /Android/.test(agent) ? "android" : "desktop";
}

export const client: ClientClass = detectClient();

async function request<T>(path: string, init?: RequestInit & { signal?: AbortSignal }): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, { credentials: "omit", ...init });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") throw error;
    throw new ApiError(0, "network", "连不上服务器，检查一下网络");
  }
  const text = await response.text();
  let body: unknown = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    // 不是 JSON：按状态码处理。
  }
  if (!response.ok) {
    const error = (body as { error?: { code?: string; message?: string } } | null)?.error;
    throw new ApiError(response.status, error?.code ?? "http", error?.message ?? `服务器返回了 ${response.status}`);
  }
  return body as T;
}

function post<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
  return request<T>(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    signal,
  });
}

export interface RecommendRequest {
  mode: "grid" | "swipe";
  category: string | null;
  limit: number;
  seen: number[];
  exclude_categories: string[];
  watchable: boolean;
  profile: unknown;
}

export function recommend(body: RecommendRequest, signal?: AbortSignal): Promise<RecommendPage> {
  return post("/api/v1/recommend", { client, ...body }, signal);
}

export function search(
  query: string,
  offset: number,
  signal?: AbortSignal,
  category?: string | null,
): Promise<{ items: Tile[]; next_offset: number | null }> {
  const params = new URLSearchParams({ q: query, client, offset: String(offset), limit: "30" });
  if (category) params.set("category", category);
  return request(`/api/v1/search?${params}`, { signal });
}

export function catalog(signal?: AbortSignal): Promise<Catalog> {
  return request(`/api/v1/catalog?client=${client}`, { signal });
}

export function lookup(ids: number[], signal?: AbortSignal): Promise<{ items: Tile[] }> {
  return post("/api/v1/items/lookup", { client, ids }, signal);
}

export function open(id: number, episode: string, signal?: AbortSignal): Promise<Opened> {
  const params = new URLSearchParams({ client });
  if (episode) params.set("episode", episode);
  return request(`/api/v1/items/${id}/open?${params}`, { signal });
}

export function pageCount(id: number, signal: AbortSignal): Promise<{ page_count: number }> {
  return request(`/api/v1/items/${id}/pages?client=${client}&count_only=true`, { signal });
}

export function pages(id: number, chapter: string, signal?: AbortSignal): Promise<PageList> {
  const params = new URLSearchParams({ client });
  if (chapter) params.set("chapter", chapter);
  return request(`/api/v1/items/${id}/pages?${params}`, { signal });
}

/** 小说一章的正文。正文是文字，由后台直接给。 */
export function text(id: number, chapter: string, signal?: AbortSignal): Promise<TextChapter> {
  const params = new URLSearchParams({ client });
  if (chapter) params.set("chapter", chapter);
  return request(`/api/v1/items/${id}/text?${params}`, { signal });
}

/** 播放入口的完整地址：带上浏览器类别。后台对它只回一条跳转。 */
export function playUrl(base: string): string {
  return `${base}${base.includes("?") ? "&" : "?"}client=${client}`;
}

/** 告诉后台这条地址播不了，让它向源站重新取一次。 */
export function reportBroken(reportUrl: string): Promise<{ status: string }> {
  return request(playUrl(reportUrl), { method: "POST" });
}

/** 匿名上报打开和喜欢，只用来算站内热度。失败了不要紧。 */
export function sendEvents(events: { opens?: number[]; likes?: number[]; unlikes?: number[] }): void {
  void post("/api/v1/events", events).catch(() => undefined);
}
