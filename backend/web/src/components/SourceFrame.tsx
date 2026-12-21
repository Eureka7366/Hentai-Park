/** 跨域页面只在沙箱中显示。load 事件不表示视频播起来了。 */
export function SourceFrame({ src, title, page }: { src: string; title: string; page?: boolean }) {
  return (
    <iframe
      key={src}
      class={page ? "stage-frame full-page" : "stage-frame"}
      src={src}
      title={title}
      referrerpolicy="no-referrer"
      sandbox="allow-scripts allow-same-origin allow-presentation"
      allow="autoplay; fullscreen; encrypted-media; picture-in-picture"
      allowFullScreen
      loading="eager"
    />
  );
}
