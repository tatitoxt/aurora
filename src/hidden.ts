import { useEffect, useState } from "react";

/** Tracks the listener hid ("Hide this song", Spotify-style). A hidden
 * track still plays when explicitly chosen, but it never enters radio,
 * autoplay or daily mixes — hiding is a taste signal, not deletion.
 * Device-local like the autoplay toggle: the machines you hide things
 * on are the machines whose radios they disappear from. */
const KEY = "noctbeat-hidden-tracks";

function load(): Set<string> {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return new Set(Array.isArray(raw) ? raw.filter((p) => typeof p === "string") : []);
  } catch {
    return new Set();
  }
}

let hidden = load();
const listeners = new Set<(paths: Set<string>) => void>();

function persist() {
  localStorage.setItem(KEY, JSON.stringify([...hidden]));
  const snapshot = new Set(hidden);
  listeners.forEach((cb) => cb(snapshot));
}

/** Lexically resolve `.`/`..` for comparison only. Playlist entries can
 * spell the same file as the scan with a different path (`../music/x.mp3`
 * vs `/music/x.mp3`); hiding must key both forms identically. This never
 * rewrites anything — unlike parse-time normalization it cannot corrupt
 * persisted playlists, and in the exotic symlink-before-`..` case it
 * degrades to a hide miss rather than a wrong playback path. Unresolvable
 * `..` of relative paths are preserved, not dropped. */
export function normalizePath(p: string): string {
  // Keys canonicalize separators to "/" so a forward-slash Windows playlist
  // entry and the backslash scan path of the same file compare equal.
  const sep = "/";
  const isAbs = /^([A-Za-z]:[\\/]|[\\/])/.test(p);
  const drive = /^[A-Za-z]:/.test(p) ? p.slice(0, 2) : "";
  const body = drive ? p.slice(2) : p;
  const out: string[] = [];
  for (const part of body.split(/[\\/]+/)) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (out.length > 0 && out[out.length - 1] !== "..") out.pop();
      else if (!isAbs) out.push("..");
    } else out.push(part);
  }
  const root = isAbs ? sep : "";
  return drive + root + out.join(sep);
}

/** Current hidden paths for non-React callers (radio/autoplay builders). */
export function hiddenPaths(): Set<string> {
  return new Set(hidden);
}

export function isHidden(path: string): boolean {
  return hidden.has(normalizePath(path));
}

/** Toggle one path; returns true when the track is now hidden. Keys are
 * stored normalized so a playlist row and its scan alias hit the same entry. */
export function toggleHidden(path: string): boolean {
  const key = normalizePath(path);
  if (hidden.has(key)) hidden.delete(key);
  else hidden.add(key);
  persist();
  return hidden.has(key);
}

export function unhide(path: string) {
  if (hidden.delete(normalizePath(path))) persist();
}

export function useHidden(): Set<string> {
  const [paths, setPaths] = useState(hiddenPaths);
  useEffect(() => {
    const cb = (next: Set<string>) => setPaths(next);
    listeners.add(cb);
    return () => {
      listeners.delete(cb);
    };
  }, []);
  return paths;
}

/** Drop hidden items from a candidate list (radio, mixes, autoplay). */
export function filterHidden<T extends { path: string }>(
  items: T[],
  paths: Set<string>,
): T[] {
  return items.filter((it) => !paths.has(normalizePath(it.path)));
}
