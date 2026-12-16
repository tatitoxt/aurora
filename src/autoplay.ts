import { useEffect, useState } from "react";
import {
  bridge,
  type PlayRecord,
  type QueueItem,
  type Track,
} from "./bridge";
import { subscribeNowPlaying } from "./useNowPlayingMeta";
import { filterHidden, hiddenPaths } from "./hidden";

/** Shared autoplay/radio setting. Playback must outlive Browse, so the
 * listener is app-level while the playbar only edits this small store. */
const KEY = "noctbeat-autoplay";
const EVENT = "noctbeat-autoplay-started";

let enabled = localStorage.getItem(KEY) === "1";
let starting = false;
let manualSeekAt = 0;
window.addEventListener("noctbeat-manual-seek", () => {
  manualSeekAt = Date.now();
});
const listeners = new Set<(on: boolean) => void>();

function setEnabled(next: boolean) {
  enabled = next;
  localStorage.setItem(KEY, next ? "1" : "0");
  listeners.forEach((cb) => cb(next));
}

export function useAutoplay(): [boolean, (next: boolean) => void] {
  const [on, setOn] = useState(enabled);
  useEffect(() => {
    const cb = (next: boolean) => setOn(next);
    listeners.add(cb);
    return () => {
      listeners.delete(cb);
    };
  }, []);
  return [on, setEnabled];
}

function shuffled<T>(items: T[], rand: () => number): T[] {
  const out = [...items];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(rand() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}

const trackKey = (title: string, artist: string) =>
  JSON.stringify([title.trim().toLowerCase(), artist.trim().toLowerCase()]);

/** Choose the next radio queue: fresh same-artist tracks first, then fresh
 * tracks from the listener's top artists, then the fresh library. Recently
 * heard tracks only fill the remaining slots, and the exact ended library
 * item is never eligible for immediate replay. */
export function buildRadioQueue(
  items: QueueItem[],
  ended: Track,
  recent: Pick<PlayRecord, "title" | "artist">[] = [],
  rand: () => number = Math.random,
  preferredArtists: string[] = [],
): QueueItem[] {
  const artist = ended.artist.trim().toLowerCase();
  // Missing tags share this sentinel across unrelated files. It is useful as
  // display metadata, but it must not become a fake same-artist affinity.
  const hasKnownSeedArtist = artist !== "" && artist !== "unknown artist";
  const seen = new Set([ended.id]);
  const candidates = items.filter((it) => {
    if (it.track.id === ended.id || it.path === ended.id) return false;
    const key = it.path || it.track.id;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  const sameArtist = hasKnownSeedArtist
    ? candidates.filter((it) => it.track.artist.trim().toLowerCase() === artist)
    : [];
  const otherArtists = hasKnownSeedArtist
    ? candidates.filter((it) => it.track.artist.trim().toLowerCase() !== artist)
    : candidates;
  const recentKeys = new Set(recent.map((r) => trackKey(r.title, r.artist)));
  const isRecent = (it: QueueItem) =>
    recentKeys.has(trackKey(it.track.title, it.track.artist));
  const preferred = new Set(
    preferredArtists
      .map((artist) => artist.trim().toLowerCase())
      // Missing tags share this sentinel across unrelated files, so it is a
      // metadata fallback rather than a meaningful favorite-artist affinity.
      .filter((artist) => artist && artist !== "unknown artist"),
  );
  const isPreferred = (it: QueueItem) =>
    preferred.has(it.track.artist.trim().toLowerCase());
  const freshSame = sameArtist.filter((it) => !isRecent(it));
  const freshPreferred = otherArtists.filter((it) => !isRecent(it) && isPreferred(it));
  const freshRest = otherArtists.filter((it) => !isRecent(it) && !isPreferred(it));
  const staleSame = sameArtist.filter(isRecent);
  const stalePreferred = otherArtists.filter((it) => isRecent(it) && isPreferred(it));
  const staleRest = otherArtists.filter((it) => isRecent(it) && !isPreferred(it));
  return [
    ...shuffled(freshSame, rand),
    ...shuffled(freshPreferred, rand),
    ...shuffled(freshRest, rand),
    ...shuffled(staleSame, rand),
    ...shuffled(stalePreferred, rand),
    ...shuffled(staleRest, rand),
  ].slice(0, 30);
}

/** App-level radio listener: when a queue naturally runs out, continue
 * with library tracks — same artist first, then the rest shuffled. */
export function useRadioAutoplay(active = true) {
  const [on] = useAutoplay();
  useEffect(() => {
    if (!on || !active) return;
    return subscribeNowPlaying((n, initial) => {
      // Autoplay reacts to a queue running out after this listener is active;
      // a stopped end-of-queue snapshot that already existed must not start it.
      if (initial || n.status !== "stopped" || starting) return;
      const ended = n.track;
      if (!ended) return;
      /* MPRIS Stop also reports `stopped`, but rewinds to zero. Radio is
         only for natural queue exhaustion near the duration. */
      // MPRIS Stop rewinds to zero; any nonzero stopped position is the
      // engine reaching the real end of the media, regardless of whether
      // playlist metadata overstated its duration.
      const naturalEnd = n.positionMs > 1000;
      if (!naturalEnd || Date.now() - manualSeekAt < 1000) return;
      starting = true;
      void Promise.all([
        bridge.libraryTracks(),
        bridge.recentPlays(30).catch((): PlayRecord[] => []),
        bridge.getStats().catch(() => null),
      ])
        .then(([items, recent, stats]) => {
          if (items.length === 0) return;
          const radio = buildRadioQueue(
            filterHidden(items, hiddenPaths()),
            ended,
            recent,
            Math.random,
            stats?.topArtists.map((artist) => artist.name) ?? [],
          );
          if (radio.length === 0) return;
          return bridge.playItems(radio, 0).then(() => {
            window.dispatchEvent(new Event(EVENT));
          });
        })
        .catch(() => {})
        .finally(() => {
          starting = false;
        });
    });
  }, [on, active]);
}

/** Affinity identity of a radio seed: the file's tags win, but a
 * playlist row's own metadata is better than a missing-tag sentinel —
 * a file without an artist tag must not erase the artist the playlist
 * declared. This identity feeds ranking only; what gets *played* is the
 * library scan item unchanged, so listening history stays consistent
 * with whatever a rescan sees (and the file is never misread as fresh
 * in a later radio). */
export function enrichRadioSeed(items: QueueItem[], seed: QueueItem): QueueItem {
  const tagged = items.find((it) => it.path === seed.path);
  if (!tagged) return seed;
  return {
    path: seed.path,
    track: {
      ...tagged.track,
      artist:
        tagged.track.artist.trim() &&
        tagged.track.artist.trim().toLowerCase() !== "unknown artist"
          ? tagged.track.artist
          : seed.track.artist,
    },
  };
}

/** Explicit track radio: starts with the seed track itself, then
 * continues with the same affinity-ordered queue the end-of-queue radio
 * would build. Unlike the passive autoplay listener, this is a direct
 * user action — it ignores the autoplay toggle. */
export async function startRadio(seed: QueueItem): Promise<void> {
  /* The library scan is the only source of full tags: playlist rows can
     be path-only entries with blank title/artist. It can also simply not
     exist (files added by dropping them in, no music folder) — the seed
     is still playable on its own, so radio degrades to a one-track queue
     instead of failing the whole action. */
  const [items, recent, stats] = await Promise.all([
    bridge.libraryTracks().catch((): QueueItem[] => []),
    bridge.recentPlays(30).catch((): PlayRecord[] => []),
    bridge.getStats().catch(() => null),
  ]);
  const tagged = items.find((it) => it.path === seed.path);
  const affinity = enrichRadioSeed(items, seed);
  const radio = buildRadioQueue(
    filterHidden(items, hiddenPaths()),
    affinity.track,
    recent,
    Math.random,
    stats?.topArtists.map((artist) => artist.name) ?? [],
  );
  await bridge.playItems([tagged ?? seed, ...radio], 0);
  window.dispatchEvent(new Event(EVENT));
}

export function onAutoplayStarted(cb: () => void): () => void {
  window.addEventListener(EVENT, cb);
  return () => window.removeEventListener(EVENT, cb);
}
