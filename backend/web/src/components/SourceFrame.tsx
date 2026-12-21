const STRICT = "allow-scripts allow-same-origin allow-presentation";
// 宽松档另外放行弹窗和表单，并带上本站的来路；仍然不能把本页带走。只对运营方按源打开、
// 并且按这一档检查过的源使用。
const RELAXED = `${STRICT} allow-popups allow-popups-to-escape-sandbox allow-forms`;

/** 跨域页面只在沙箱中显示。load 事件不表示视频播起来了。 */
export function SourceFrame({ src, title, page, mode }: {
  src: string; title: string; page?: boolean; mode?: "strict" | "relaxed";
}) {
  const relaxed = mode === "relaxed";
  return (
    <iframe
      key={`${mode ?? "strict"}:${src}`}
      class={page ? "stage-frame full-page" : "stage-frame"}
      src={src}
      title={title}
      referrerpolicy={relaxed ? "strict-origin" : "no-referrer"}
      sandbox={relaxed ? RELAXED : STRICT}
      allow="autoplay; fullscreen; encrypted-media; picture-in-picture"
      allowFullScreen
      loading="eager"
    />
  );
}
