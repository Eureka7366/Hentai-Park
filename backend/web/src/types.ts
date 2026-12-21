// 后台接口返回的数据形状。字段含义见 backend/docs/API.md。

export type Kind = "video" | "voice" | "comic" | "novel" | "article";
export type Way = "direct" | "embed" | "external";
export type Why = "interest" | "hot" | "explore" | "probe";
export type ClientClass = "ios" | "android" | "desktop";
export type Strength = "conservative" | "standard" | "bold";

export interface Tile {
  id: number;
  kind: Kind;
  category: string;
  source: string;
  title: string;
  subtitle: string;
  cover: { url: string; aspect: number | null };
  duration_seconds: number | null;
  page_count?: number | null;
  language: string;
  tags: string[];
  title_tags?: string[];
  authors: string[];
  orientation: "" | "portrait" | "landscape" | "square";
  region: string;
  skin: string;
  hot_rank: number | null;
  way: Way;
  can_try?: boolean;
  source_url?: string | null;
  play?: { url: string; report_url: string };
  why?: Why;
}

export interface Explain {
  maturity: number;
  main: string | null;
  marginal: string[];
  interest: number;
  hot: number;
  explore: number;
  probe: number;
}

export interface RecommendPage {
  client: ClientClass;
  items: Tile[];
  explain: Explain;
}

export type ArticleBlock =
  | { type: "text"; text: string }
  | { type: "quote"; text: string }
  | { type: "image"; url: string; caption?: string }
  | { type: "video"; play_url: string; report_url: string; preview: string | null; caption?: string };

export type Watch =
  | { way: "direct"; blocks: ArticleBlock[]; truncated?: boolean }
  | { way: "direct"; play_url: string; report_url: string; format: "file" | "hls" | null; qualities: number[] }
  | { way: "direct"; pages_url: string }
  | { way: "direct"; text_url: string }
  | { way: "direct"; error: string }
  | { way: "embed"; url: string; mode?: "strict" | "relaxed" }
  | { way: "external"; url: string | null };

export interface Opened extends Tile {
  description: string;
  episodes: { id: string; title: string }[];
  source_url: string | null;
  watch: Watch;
  frames?: string[];
  /** 嵌入页用哪一档沙箱。 */
  frame_mode?: "strict" | "relaxed";
  alternatives?: { url: string; format: "file" | "hls"; quality: number }[];
}

export interface PageList {
  chapter: string;
  pages: { url: string; width?: number; height?: number }[];
}

export interface TextChapter {
  chapter: string;
  title: string;
  paragraphs: string[];
  /** 这一章太长，后面的没有收进来。 */
  truncated: boolean;
}

export interface Catalog {
  suggestions?: Record<string, string[]>;
  categories: { key: string; count: number }[];
  tags: { tag: string; count: number }[];
}
