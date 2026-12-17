import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";

import { catalog } from "../api";
import { SOURCE_URL } from "../config";
import { useProfileView, useStorage } from "../hooks";
import { categoryLabel } from "../labels";
import { resetProfile } from "../profile";
import { type Settings, clearHistory, updateSettings } from "../storage";
import { toast } from "../toast";
import type { Catalog, Strength } from "../types";

const STRENGTHS: { key: Strength; label: string; detail: string }[] = [
  { key: "conservative", label: "保守", detail: "慢慢跟着你的口味变，多数时候还是各类都推一些。" },
  { key: "standard", label: "标准", detail: "看过几次就明显偏向你喜欢的，同时保留一部分新鲜内容。" },
  { key: "bold", label: "大胆", detail: "很快集中到你喜欢的内容上，也更常拿没见过的类型来试。" },
];

export function SettingsPage({ active }: { active: boolean }) {
  const settings = useStorage();
  const [categories, setCategories] = useState<Catalog["categories"]>([]);

  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    catalog(controller.signal).then(
      (value) => setCategories(value.categories),
      () => undefined,
    );
    return () => controller.abort();
  }, [active]);

  const strength = STRENGTHS.find((entry) => entry.key === settings.strength) ?? STRENGTHS[1]!;
  const flipCategory = (key: string) => {
    const excluded = settings.excluded.includes(key) ? settings.excluded.filter((entry) => entry !== key) : [...settings.excluded, key];
    updateSettings({ excluded });
  };
  // 已经排除、但目录里暂时没有内容的分类也要列出来，否则没法取消排除。
  const keys = [...new Set([...categories.map((entry) => entry.key), ...settings.excluded])];

  return (
    <div class="page is-narrow">
      <h1 class="page-title">设置</h1>

      <section class="card">
        <h2>推荐</h2>
        <Row label="推荐强度" detail={strength.detail} stacked>
          <Choice
            label="推荐强度"
            value={settings.strength}
            options={STRENGTHS.map((entry) => [entry.key, entry.label])}
            onChange={(value) => updateSettings({ strength: value })}
          />
        </Row>
        <Row label="画面方向" detail="优先推荐这种方向的视频和图片。" stacked>
          <Choice
            label="画面方向"
            value={settings.orientation}
            options={[
              ["", "不限"],
              ["portrait", "竖屏"],
              ["landscape", "横屏"],
            ]}
            onChange={(value) => updateSettings({ orientation: value })}
          />
        </Row>
        <Toggle
          label="只看能在这里看的"
          detail="不显示只能“去源站看”的内容。"
          checked={settings.watchableOnly}
          onChange={(value) => updateSettings({ watchableOnly: value })}
        />
        {keys.length > 0 && (
          <Row label="内容范围" detail="取消勾选的分类不会再出现在推荐里。" stacked>
            <div class="chips is-wrap">
              {keys.map((key) => (
                <button type="button" class="chip" key={key} aria-pressed={!settings.excluded.includes(key)} onClick={() => flipCategory(key)}>
                  {categoryLabel(key)}
                </button>
              ))}
            </div>
          </Row>
        )}
      </section>

      <section class="card">
        <h2>播放</h2>
        <Toggle
          label="悬停预览"
          detail="格子模式下，鼠标停在视频上时静音预览开头。只在有鼠标的设备上生效。"
          checked={settings.hoverPreview}
          onChange={(value) => updateSettings({ hoverPreview: value })}
        />
        <Toggle
          label="沉浸模式自动播放"
          detail="滑到哪条就播哪条。关掉后要点一下才播。"
          checked={settings.autoplay}
          onChange={(value) => updateSettings({ autoplay: value })}
        />
      </section>

      <section class="card">
        <h2>外观</h2>
        <Row label="主题" stacked>
          <Choice
            label="主题"
            value={settings.theme}
            options={[
              ["system", "跟随系统"],
              ["light", "浅色"],
              ["dark", "深色"],
            ]}
            onChange={(value) => updateSettings({ theme: value })}
          />
        </Row>
      </section>

      <section class="card">
        <h2>隐私</h2>
        <Toggle
          label="无痕浏览"
          detail="打开后不记历史，看的内容不影响推荐，也不向服务器上报。"
          checked={settings.incognito}
          onChange={(value) => updateSettings({ incognito: value })}
        />
        <Row label="历史记录" detail="只存在这台设备上。">
          <button
            type="button"
            class="button"
            onClick={() => {
              clearHistory();
              toast("历史已清空");
            }}
          >
            清空
          </button>
        </Row>
        <Row label="兴趣画像" detail="清空后推荐从头开始，先给各分类的热门内容。">
          <button
            type="button"
            class="button"
            onClick={() => {
              if (window.confirm("清空兴趣画像？推荐会从头开始学习。")) {
                resetProfile();
                toast("画像已清空");
              }
            }}
          >
            清空
          </button>
        </Row>
      </section>

      <ProfileCard />

      <section class="card">
        <h2>关于</h2>
        <p class="muted">
          视频、音频和图片都由你的浏览器直接向源站取，本服务不保存也不转发这些内容，只提供目录和播放地址。兴趣画像只存在这台设备上，每次请求推荐时随请求带上，服务器不留存。
        </p>
        <p class="muted">
          本服务以 AGPL-3.0 许可发布，
          <a href={SOURCE_URL} target="_blank" rel="noopener noreferrer">
            源代码在这里
          </a>
          。
        </p>
      </section>
    </div>
  );
}

function ProfileCard() {
  const view = useProfileView();
  // 只见过几条的分类还说明不了什么，先不列。
  const known = view.categories.filter((entry) => entry.shown >= 5);
  return (
    <section class="card">
      <h2>系统眼里的你</h2>
      {known.length === 0 && view.likedTags.length === 0 ? (
        <p class="muted">还没有足够的记录。现在给你的主要是各分类、各网站的热门内容；看得越多，推荐越贴近你。</p>
      ) : (
        <>
          {known.length > 0 && (
            <ul class="meters">
              {known.map((entry) => (
                <li key={entry.key}>
                  <span class="meter-label">{categoryLabel(entry.key)}</span>
                  <span class="meter" role="img" aria-label={`兴趣 ${Math.round(entry.mean * 100)}%`}>
                    <span style={{ transform: `scaleX(${entry.mean})` }} />
                  </span>
                  <span class="meter-note">{entry.marginal ? "很少点，只偶尔试一条" : `${Math.round(entry.mean * 100)}%`}</span>
                </li>
              ))}
            </ul>
          )}
          {view.likedTags.length > 0 && (
            <Row label="常看的标签" stacked>
              <div class="chips is-wrap">
                {view.likedTags.map((tag) => (
                  <span class="chip is-static" key={tag}>
                    {tag}
                  </span>
                ))}
              </div>
            </Row>
          )}
          {view.dislikedTags.length > 0 && (
            <Row label="不太感兴趣的标签" stacked>
              <div class="chips is-wrap">
                {view.dislikedTags.map((tag) => (
                  <span class="chip is-static" key={tag}>
                    {tag}
                  </span>
                ))}
              </div>
            </Row>
          )}
        </>
      )}
    </section>
  );
}

function Row(props: { label: string; detail?: string; stacked?: boolean; children: ComponentChildren }) {
  return (
    <div class={props.stacked ? "row is-stacked" : "row"}>
      <div class="row-text">
        <p class="row-label">{props.label}</p>
        {props.detail && <p class="row-detail">{props.detail}</p>}
      </div>
      <div class="row-control">{props.children}</div>
    </div>
  );
}

function Toggle(props: { label: string; detail: string; checked: boolean; onChange: (value: boolean) => void }) {
  return (
    <label class="row">
      <span class="row-text">
        <span class="row-label">{props.label}</span>
        <span class="row-detail">{props.detail}</span>
      </span>
      <input type="checkbox" class="switch" role="switch" checked={props.checked} onChange={(event) => props.onChange(event.currentTarget.checked)} />
    </label>
  );
}

function Choice<K extends keyof Settings & string, V extends Settings[K] & string>(props: {
  label: string;
  value: V;
  options: [V, string][];
  onChange: (value: V) => void;
}) {
  return (
    <div class="segmented is-text" role="group" aria-label={props.label}>
      {props.options.map(([key, label]) => (
        <button type="button" key={key} aria-pressed={props.value === key} onClick={() => props.onChange(key)}>
          {label}
        </button>
      ))}
    </div>
  );
}
