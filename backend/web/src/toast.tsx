import { useEffect, useState } from "preact/hooks";

let push: ((text: string) => void) | null = null;

/** 在屏幕底部短暂提示一句话。 */
export function toast(text: string): void {
  push?.(text);
}

export function ToastHost() {
  const [message, setMessage] = useState<{ text: string; key: number } | null>(null);
  useEffect(() => {
    push = (text) => setMessage({ text, key: Date.now() });
    return () => {
      push = null;
    };
  }, []);
  useEffect(() => {
    if (!message) return;
    const timer = window.setTimeout(() => setMessage(null), 2600);
    return () => window.clearTimeout(timer);
  }, [message]);
  return (
    <div class="toast-host" role="status" aria-live="polite">
      {message && (
        <div class="toast" key={message.key}>
          {message.text}
        </div>
      )}
    </div>
  );
}
