// 电脑上“去源站看”用一个并排的小窗打开，不离开当前页面。手机上没有小窗，照常开新标签页。
import { client } from "./api";

const NAME = "park-source";

/**
 * 链接的点击处理：电脑上改用小窗打开。打不开（被拦截）或按着修饰键时什么也不做，
 * 让链接按原样在新标签页打开。
 */
export function openBeside(event: MouseEvent): void {
  const link = event.currentTarget as HTMLAnchorElement | null;
  if (client !== "desktop" || !link?.href || event.button !== 0
    || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  const available = { width: window.screen.availWidth, height: window.screen.availHeight };
  const width = Math.round(Math.min(1280, Math.max(640, available.width * 0.6)));
  const height = Math.round(Math.min(available.height * 0.9, width * 9 / 16 + 160));
  const left = Math.max(0, Math.round(window.screenX + window.outerWidth - width - 24));
  const top = Math.max(0, Math.round(window.screenY + 72));
  // 先开一个空白窗口拿到句柄，才能知道有没有被拦截；它沿用本页“不带来路”的规则。
  const opened = window.open("", NAME, `popup=yes,width=${width},height=${height},left=${left},top=${top}`);
  if (!opened) return;
  event.preventDefault();
  try {
    opened.opener = null;
    opened.location.replace(link.href);
    opened.focus();
  } catch {
    // 同名窗口里已经是源站页面时改不了它的地址：关掉，让浏览器重新开一个。
    opened.close();
    window.open(link.href, "_blank", "noopener,noreferrer");
  }
}
