import { Icon } from "../icons";
import { KIND_LABELS } from "../labels";
import type { Kind } from "../types";

const tabs = ["all", "video", "comic", "voice", "novel", "feed"] as const;
const labels = { ...KIND_LABELS, all: "综合", feed: "吃瓜" };

export function KindIcon({ kind }: { kind: Kind }) {
  return (
    <span class="kind-icon" role="img" title={labels[kind]} aria-label={labels[kind]}>
      <Icon name={kind === "article" ? "feed" : kind} width="16" height="16" />
    </span>
  );
}

export function CategoryTabs({ selected, select }: {
  selected: string | null;
  select: (key: string | null) => void;
}) {
  return (
    <nav class="category-tabs" aria-label="分类">
      {tabs.map((key) => (
        <button type="button" key={key} aria-pressed={(selected ?? "all") === key}
          onClick={(event) => {
            select(key === "all" ? null : key);
            event.currentTarget.scrollIntoView({ block: "nearest", inline: "nearest" });
          }}>
          <Icon name={key} width="20" height="20" />
          {labels[key]}
        </button>
      ))}
    </nav>
  );
}
