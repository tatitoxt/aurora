import type { LrcLine } from "./bridge";

export function formatTime(ms: number): string {
  const s = Math.floor(Math.max(0, ms) / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Insert text into an input value without deleting the existing suffix when
 * the result reaches `limit` Unicode code points. Selection offsets and the
 * returned caret remain in the UTF-16 units used by HTML inputs. */
export function insertLimitedText(
  value: string,
  start: number,
  end: number,
  insert: string,
  limit: number,
): { text: string; caret: number; accepted: string } {
  const before = value.slice(0, start);
  const after = value.slice(end);
  const room = Math.max(
    0,
    limit - Array.from(before).length - Array.from(after).length,
  );
  const accepted = Array.from(insert).slice(0, room).join("");
  const head = before + accepted;
  return { text: head + after, caret: head.length, accepted };
}

/** Canonical BCP-47 locale for Intl, accepting legacy underscore tags and
 * falling back to English instead of throwing on imported settings. */
export function canonicalLocale(lang: string): string {
  try {
    return Intl.getCanonicalLocales(lang.replace(/_/g, "-"))[0] ?? "en";
  } catch {
    return "en";
  }
}

/** Compact localized duration for stats surfaces ("5 min", "2 h 5 min"). */
export function formatDuration(ms: number, lang: string): string {
  const locale = canonicalLocale(lang);
  const unit = (value: number, name: "second" | "minute" | "hour") =>
    new Intl.NumberFormat(locale, {
      style: "unit",
      unit: name,
      unitDisplay: "short",
    }).format(value);
  const s = Math.round(Math.max(0, ms) / 1000);
  if (s < 60) return unit(s, "second");
  const m = Math.floor(s / 60);
  if (m < 60) return unit(m, "minute");
  const h = Math.floor(m / 60);
  const rest = m % 60;
  return rest ? `${unit(h, "hour")} ${unit(rest, "minute")}` : unit(h, "hour");
}

/** Last line at or before pos; -1 before the first line. */
export function activeLyricIndex(lines: LrcLine[], posMs: number): number {
  if (!lines.length || posMs < lines[0].atMs) return -1;
  let lo = 0,
    hi = lines.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (lines[mid].atMs <= posMs) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Ease-out pulse: 1 right after a beat, decaying to 0 over `decayMs`. */
export function beatPulse(
  lastBeatMs: number,
  nowMs: number,
  decayMs = 320,
): number {
  const t = Math.max(0, nowMs - lastBeatMs) / decayMs;
  return t >= 1 ? 0 : 1 - t * t;
}

/** Split a lyric line into text tokens, flagging adlibs — background
 * vocals conventionally written inside parentheses — so renderers can
 * style them smaller and dimmer than the lead words. */
export function adlibSegments(
  text: string,
): { text: string; adlib: boolean }[] {
  const out: { text: string; adlib: boolean }[] = [];
  let depth = 0;
  let buf = "";
  const flush = () => {
    if (buf)
      out.push({
        text: buf,
        adlib: depth > 0 || /^\s*\(/.test(buf) || /\)\s*$/.test(buf),
      });
    buf = "";
  };
  for (const ch of text) {
    if (ch === "(") {
      flush();
      depth++;
      buf += ch;
    } else if (ch === ")") {
      depth = Math.max(0, depth - 1);
      buf += ch;
      flush();
    } else {
      buf += ch;
    }
  }
  flush();
  return out;
}

/** Per-word adlib flags for already-tokenized lyrics: a word is an adlib
 * when it sits inside an open parenthesis group. */
export function adlibMask(words: string[]): boolean[] {
  const mask: boolean[] = [];
  let depth = 0;
  for (const w of words) {
    const starts = depth > 0 || w.includes("(");
    mask.push(starts);
    for (const ch of w) {
      if (ch === "(") depth++;
      else if (ch === ")") depth = Math.max(0, depth - 1);
    }
  }
  return mask;
}

/** Artist cards for a song list: first artwork per artist, max 8. Collab
 *  credits ("A & B") are hidden when a credited artist has its own card;
 *  punctuated names like "Earth, Wind & Fire" stay whole. */
export function artistCards(
  songs: { artist: string; artworkUrl: string }[],
): [string, string][] {
  const seen = new Map<string, string>();
  for (const s of songs) {
    if (s.artist && !seen.has(s.artist)) seen.set(s.artist, s.artworkUrl);
  }
  const names = [...seen.keys()];
  return [...seen]
    .filter(([n]) => {
      const parts = n.split(/\s*(?:,|&|\bfeat\.?|\bx\b)\s*/i);
      return !(
        parts.length > 1 && names.some((o) => o !== n && parts.includes(o))
      );
    })
    .slice(0, 8);
}

/** Provider host reported by the browser extension → friendly label + picker id. */
/** WebKitGTK: transparent windows leave stale paint, so Linux stays opaque. */
export const isLinux = () =>
  typeof navigator !== "undefined" &&
  /Linux/.test(navigator.userAgent) &&
  !/Android/.test(navigator.userAgent);

export const EXT_HOSTS: [RegExp, string, string][] = [
  [/(^|\.)youtube\.com/, "YouTube Music", "youtube"],
  [/open\.spotify\.com/, "Spotify", "spotify"],
  [/soundcloud\.com/, "SoundCloud", "soundcloud"],
  [/music\.apple\.com/, "Apple Music", "apple"],
  [/listen\.tidal\.com/, "Tidal", "tidal"],
  [/music\.amazon\./, "Amazon Music", "amazon"],
];
export const extLabel = (host: string) =>
  EXT_HOSTS.find(([re]) => re.test(host))?.[1] ?? host;
export const extProviderId = (host: string | null | undefined) =>
  (host && EXT_HOSTS.find(([re]) => re.test(host))?.[2]) ?? null;
