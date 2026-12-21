import { useEffect, useState } from "preact/hooks";

import { type ProfileView, profileView, subscribeProfile } from "./profile";
import { type Settings, getSettings, subscribe } from "./storage";

/** 设置、收藏或历史变了就重新渲染。 */
export function useStorage(): Settings {
  const [, bump] = useState(0);
  useEffect(() => subscribe(() => bump((n) => n + 1)), []);
  return getSettings();
}

export function useProfileView(): ProfileView {
  const [, bump] = useState(0);
  useEffect(() => subscribeProfile(() => bump((n) => n + 1)), []);
  return profileView();
}

export interface Route {
  /** `home`、`search`、`library`、`settings` 之一。 */
  tab: "home" | "search" | "library" | "settings";
  /** 打开着的作品。 */
  item: number | null;
  query: string;
  category: string | null;
}

function parse(hash: string): Route {
  const [path = "", queryText = ""] = hash.replace(/^#\/?/, "").split("?");
  const params = new URLSearchParams(queryText);
  const [head, value] = path.split("/");
  const base = params.get("from");
  const selected = params.get("category") ?? "";
  const category = ["video", "comic", "voice", "novel", "feed"].includes(selected) ? selected : null;
  const tab = (name: string | null | undefined): Route["tab"] =>
    name === "search" || name === "library" || name === "settings" ? name : "home";
  if (head === "item" && value && /^\d{1,15}$/.test(value)) {
    return { tab: tab(base), item: Number(value), query: params.get("q") ?? "", category };
  }
  return { tab: tab(head), item: null, query: params.get("q") ?? "", category };
}

/** 用地址栏的 # 部分做路由：浏览器的后退、前进和刷新都照常工作。 */
export function useRoute(): Route {
  const [route, setRoute] = useState(() => parse(location.hash));
  useEffect(() => {
    const update = () => setRoute(parse(location.hash));
    window.addEventListener("hashchange", update);
    return () => window.removeEventListener("hashchange", update);
  }, []);
  return route;
}

export function itemHref(id: number, route: Route): string {
  const params = new URLSearchParams();
  if (route.tab !== "home") params.set("from", route.tab);
  if (route.query) params.set("q", route.query);
  if (route.category) params.set("category", route.category);
  const query = params.toString();
  return `#/item/${id}${query ? `?${query}` : ""}`;
}

export function tabHref(tab: Route["tab"], query = "", category: string | null = null): string {
  const base = tab === "home" ? "#/" : `#/${tab}`;
  const params = new URLSearchParams();
  if (query) params.set("q", query);
  if (category) params.set("category", category);
  return params.size ? `${base}?${params}` : base;
}

/** 关掉作品详情：能后退就后退（保住列表的位置），否则回到所在的页。 */
export function closeItem(route: Route): void {
  if (history.length > 1 && sessionStorage.getItem("park.internal") === "1") history.back();
  else location.hash = tabHref(route.tab, route.query, route.category);
}

/** 记下“这次访问是从站内点进来的”，后退才不会退到外面去。 */
export function markInternalNavigation(): void {
  try {
    sessionStorage.setItem("park.internal", "1");
  } catch {
    // 不能用会话存储时，关闭详情就走替换地址的路。
  }
}

/** 视口是否够宽、有鼠标：这种设备才有悬停预览。 */
export function canHover(): boolean {
  return window.matchMedia("(hover: hover) and (pointer: fine)").matches;
}
