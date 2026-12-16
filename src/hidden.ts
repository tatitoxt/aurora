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

/** Current hidden paths for non-React callers (radio/autoplay builders). */
export function hiddenPaths(): Set<string> {
  return new Set(hidden);
}

export function isHidden(path: string): boolean {
  return hidden.has(path);
}

/** Toggle one path; returns true when the track is now hidden. */
export function toggleHidden(path: string): boolean {
  if (hidden.has(path)) hidden.delete(path);
  else hidden.add(path);
  persist();
  return hidden.has(path);
}

export function unhide(path: string) {
  if (hidden.delete(path)) persist();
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
  return items.filter((it) => !paths.has(it.path));
}
