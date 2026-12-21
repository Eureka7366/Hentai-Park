// “只差播放清单”的源：后台给一张分片地址表，清单在这里拼。
// 分片、密钥和初始化段都由浏览器直接向源站取，后台不经手。

interface SegmentTable {
  target: number;
  sequence: number;
  prefix: string;
  suffix: string;
  keys: { url: string; iv: string | null }[];
  maps: { url: string; range: string | null }[];
  segments: { u: string; d: string; k?: number; m?: number; r?: string; x?: boolean }[];
}

const TABLE_PATH = /^\/api\/v1\/items\/\d+\/segments(\?|$)/;
const NUMBER = /^\d+(\.\d+)?$/;
const RANGE = /^\d+(@\d+)?$/;
const IV = /^0[xX][0-9a-fA-F]{1,32}$/;

/** 这个播放地址是不是分片地址表的入口。 */
export function isSegmentTable(url: string): boolean {
  return TABLE_PATH.test(url);
}

/** 清单里的地址只能是 HTTPS，并且不含会破坏清单结构的字符。 */
function address(url: string): string {
  if (!url.startsWith("https://") || /["\s\\]/.test(url)) throw new Error("bad address");
  return url;
}

/** 把地址表拼成一份点播清单。任何一项不合规就整份作废。 */
export function buildManifest(table: SegmentTable): string {
  if (!Number.isInteger(table.target) || table.target < 0 || !Number.isInteger(table.sequence) || table.sequence < 0
    || !Array.isArray(table.segments) || table.segments.length === 0) {
    throw new Error("bad table");
  }
  const ranged = table.maps.length > 0 || table.segments.some((segment) => segment.r);
  const lines = [
    "#EXTM3U",
    `#EXT-X-VERSION:${table.maps.length > 0 ? 7 : ranged ? 4 : 3}`,
    `#EXT-X-TARGETDURATION:${table.target}`,
    `#EXT-X-MEDIA-SEQUENCE:${table.sequence}`,
    "#EXT-X-PLAYLIST-TYPE:VOD",
  ];
  let key: number | undefined;
  let map: number | undefined;
  for (const segment of table.segments) {
    if (!NUMBER.test(segment.d)) throw new Error("bad duration");
    if (segment.x) lines.push("#EXT-X-DISCONTINUITY");
    if (segment.k !== key) {
      key = segment.k;
      if (key === undefined) {
        lines.push("#EXT-X-KEY:METHOD=NONE");
      } else {
        const entry = table.keys[key];
        if (!entry) throw new Error("bad key");
        if (entry.iv !== null && !IV.test(entry.iv)) throw new Error("bad iv");
        lines.push(`#EXT-X-KEY:METHOD=AES-128,URI="${address(entry.url)}"${entry.iv ? `,IV=${entry.iv}` : ""}`);
      }
    }
    if (segment.m !== map && segment.m !== undefined) {
      map = segment.m;
      const entry = table.maps[map];
      if (!entry) throw new Error("bad map");
      if (entry.range !== null && !RANGE.test(entry.range)) throw new Error("bad range");
      lines.push(`#EXT-X-MAP:URI="${address(entry.url)}"${entry.range ? `,BYTERANGE="${entry.range}"` : ""}`);
    }
    if (segment.r !== undefined) {
      if (!RANGE.test(segment.r)) throw new Error("bad range");
      lines.push(`#EXT-X-BYTERANGE:${segment.r}`);
    }
    lines.push(`#EXTINF:${segment.d},`, address(`${table.prefix}${segment.u}${table.suffix}`));
  }
  lines.push("#EXT-X-ENDLIST", "");
  return lines.join("\n");
}

/** 取地址表并拼出清单文本。 */
export async function assemble(url: string, signal?: AbortSignal): Promise<string> {
  const response = await fetch(url, { headers: { accept: "application/json" }, signal });
  if (!response.ok) throw new Error(`segments ${response.status}`);
  return buildManifest(await response.json() as SegmentTable);
}
