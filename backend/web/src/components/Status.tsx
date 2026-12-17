import type { ComponentChildren } from "preact";

/** 加载中的占位格子，排列与真正的格子一致。 */
export function GridSkeleton({ count = 12 }: { count?: number }) {
  return (
    <div class="grid-skeleton" aria-hidden="true">
      {Array.from({ length: count }, (_, index) => (
        <div class="skeleton-tile" key={index}>
          <div class={index % 3 === 0 ? "skeleton-cover is-tall" : "skeleton-cover"} />
          <div class="skeleton-line" />
          <div class="skeleton-line is-short" />
        </div>
      ))}
    </div>
  );
}

/** 空、失败、结束等状态：说清发生了什么，以及能做什么。 */
export function Notice(props: { title: string; detail?: string; action?: { label: string; run: () => void }; children?: ComponentChildren }) {
  return (
    <div class="notice" role="status">
      <p class="notice-title">{props.title}</p>
      {props.detail && <p class="notice-detail">{props.detail}</p>}
      {props.children}
      {props.action && (
        <button type="button" class="button" onClick={props.action.run}>
          {props.action.label}
        </button>
      )}
    </div>
  );
}

export function Spinner({ label = "正在加载" }: { label?: string }) {
  return (
    <div class="spinner" role="status" aria-label={label}>
      <span />
    </div>
  );
}
