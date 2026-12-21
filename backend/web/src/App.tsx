import { useEffect, useRef, useState } from "preact/hooks";

import { catalog } from "./api";
import { type Route, markInternalNavigation, tabHref, useRoute, useStorage } from "./hooks";
import { Icon, type IconName } from "./icons";
import { Detail } from "./pages/Detail";
import { Home } from "./pages/Home";
import { Library } from "./pages/Library";
import { SearchPage } from "./pages/SearchPage";
import { SettingsPage } from "./pages/SettingsPage";
import { seedTags } from "./profile";
import { updateSettings } from "./storage";
import { ToastHost } from "./toast";

const TABS: { key: Route["tab"]; label: string; icon: IconName }[] = [
  { key: "home", label: "首页", icon: "home" },
  { key: "search", label: "搜索", icon: "search" },
  { key: "library", label: "收藏", icon: "heart" },
  { key: "settings", label: "设置", icon: "settings" },
];

export function App() {
  const settings = useStorage();
  const route = useRoute();

  useEffect(() => {
    const root = document.documentElement;
    if (settings.theme === "system") delete root.dataset.theme;
    else root.dataset.theme = settings.theme;
  }, [settings.theme]);

  // 站内点过链接之后，关闭详情才用“后退”。
  useEffect(() => {
    const onClick = (event: MouseEvent) => {
      if ((event.target as Element | null)?.closest?.("a[href^='#']")) markInternalNavigation();
    };
    document.addEventListener("click", onClick);
    return () => document.removeEventListener("click", onClick);
  }, []);

  if (!settings.adult) return <AgeGate />;
  if (!settings.onboarded) return <Onboarding />;
  return <Shell route={route} />;
}

function Shell({ route }: { route: Route }) {
  // 去过的页一直留着：切回来时内容和滚动位置都还在。
  const visited = useRef(new Set<Route["tab"]>(["home"]));
  visited.current.add(route.tab);
  const covered = route.item !== null;
  const view = (tab: Route["tab"]) => ({
    class: route.tab === tab ? "view" : "view is-hidden",
    inert: route.tab !== tab || covered,
    "aria-hidden": route.tab !== tab || covered,
  });
  const shown = (tab: Route["tab"]) => route.tab === tab && !covered;

  return (
    <div class="shell">
      <nav class="nav" aria-label="主导航" inert={covered}>
        <a class="nav-brand" href="#/" aria-label="Park 首页">
          Park
        </a>
        {TABS.map((tab) => (
          <a class="nav-item" key={tab.key} href={tabHref(tab.key)} aria-current={route.tab === tab.key ? "page" : undefined}>
            <Icon name={tab.icon} />
            <span>{tab.label}</span>
          </a>
        ))}
      </nav>
      <main class="views">
        <section {...view("home")}>
          <Home route={route} active={shown("home")} />
        </section>
        {visited.current.has("search") && (
          <section {...view("search")}>
            <SearchPage route={route} active={shown("search")} />
          </section>
        )}
        {visited.current.has("library") && (
          <section {...view("library")}>
            <Library route={route} active={shown("library")} />
          </section>
        )}
        {visited.current.has("settings") && (
          <section {...view("settings")}>
            <SettingsPage active={shown("settings")} />
          </section>
        )}
      </main>
      {route.item !== null && <Detail key={route.item} id={route.item} route={route} />}
      <ToastHost />
    </div>
  );
}

function AgeGate() {
  return (
    <div class="gate">
      <div class="gate-card" role="dialog" aria-modal="true" aria-labelledby="gate-title">
        <p class="gate-brand">Park</p>
        <h1 id="gate-title">仅限成年人</h1>
        <p>这里的内容只面向年满 18 岁的成年人。继续之前，请确认你已成年，并且所在地区允许浏览这类内容。</p>
        <div class="gate-actions">
          <button type="button" class="button is-primary" onClick={() => updateSettings({ adult: true })}>
            我已年满 18 岁
          </button>
          <a class="button" href="about:blank" rel="noreferrer">
            离开
          </a>
        </div>
      </div>
    </div>
  );
}

function Onboarding() {
  const [tags, setTags] = useState<string[] | null>(null);
  const [picked, setPicked] = useState<string[]>([]);

  useEffect(() => {
    const controller = new AbortController();
    catalog(controller.signal).then(
      (value) => {
        const top = value.tags.slice(0, 24).map((entry) => entry.tag);
        // 目录里还没有标签可选：直接进首页，从热门内容开始。
        if (top.length === 0) updateSettings({ onboarded: true });
        else setTags(top);
      },
      () => updateSettings({ onboarded: true }),
    );
    return () => controller.abort();
  }, []);

  const finish = (chosen: string[]) => {
    if (chosen.length > 0) seedTags(chosen);
    updateSettings({ onboarded: true });
  };

  return (
    <div class="gate">
      <div class="gate-card is-wide" role="dialog" aria-modal="true" aria-labelledby="onboard-title">
        <h1 id="onboard-title">挑几个感兴趣的</h1>
        <p>选不选都可以。不选的话先给你各分类的热门内容，之后会跟着你看的东西慢慢调整。</p>
        {tags === null ? (
          <div class="gate-loading" role="status" aria-label="正在加载" />
        ) : (
          <div class="chips is-wrap">
            {tags.map((tag) => (
              <button
                type="button"
                class="chip"
                key={tag}
                aria-pressed={picked.includes(tag)}
                onClick={() => setPicked((before) => (before.includes(tag) ? before.filter((entry) => entry !== tag) : [...before, tag]))}
              >
                {tag}
              </button>
            ))}
          </div>
        )}
        <div class="gate-actions">
          <button type="button" class="button is-primary" onClick={() => finish(picked)}>
            {picked.length > 0 ? `选好了（${picked.length}）` : "直接开始"}
          </button>
          {picked.length > 0 && (
            <button type="button" class="button" onClick={() => finish([])}>
              跳过
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
