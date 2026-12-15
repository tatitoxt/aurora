import { useEffect, useState } from "react";
import { bridge, subscribe, type NowPlaying } from "./bridge";

type NowPlayingListener = (n: NowPlaying, initial: boolean) => void;

/* One backend subscription per webview, fanout locally. Position-sensitive
 * leaves often coexist (lyrics, seek row, video); giving each its own Tauri
 * listener and initial command would multiply identical IPC traffic. */
const liveListeners = new Set<NowPlayingListener>();
let latestNowPlaying: NowPlaying | null = null;
let newestStoreStamp = 0;
let stopLiveSubscription: (() => void) | null = null;
let initialRetryTimer: ReturnType<typeof setTimeout> | null = null;
let liveGeneration = 0;

const INITIAL_RETRY_ATTEMPTS = 50;
const INITIAL_RETRY_MS = 100;

function publishNowPlaying(n: NowPlaying, initial = false) {
  // The initial command response can be delivered after a newer event. Event
  // delivery itself is ordered, so only cross-channel ordering needs this guard.
  if (n.updatedAtMs < newestStoreStamp) return;
  newestStoreStamp = n.updatedAtMs;
  latestNowPlaying = n;
  liveListeners.forEach((cb) => cb(n, initial));
}

function startNowPlayingStore() {
  if (stopLiveSubscription) return;
  const generation = ++liveGeneration;
  const loadInitial = (attempt: number) => {
    void bridge
      .getNowPlaying()
      .then((n) => {
        if (generation === liveGeneration) publishNowPlaying(n, true);
      })
      .catch(() => {
        /* Cold native startup can route the first command before Tauri's IPC
         * handler is ready. Playing snapshots emit only on meaningful metadata
         * changes now, so dropping that one snapshot can leave the UI idle
         * forever; retry briefly while this webview still needs the stream. */
        if (generation !== liveGeneration || attempt + 1 >= INITIAL_RETRY_ATTEMPTS) {
          return;
        }
        initialRetryTimer = setTimeout(() => loadInitial(attempt + 1), INITIAL_RETRY_MS);
      });
  };
  loadInitial(0);
  stopLiveSubscription = subscribe<NowPlaying>("now-playing", publishNowPlaying);
}

function stopNowPlayingStore() {
  liveGeneration += 1;
  if (initialRetryTimer) clearTimeout(initialRetryTimer);
  initialRetryTimer = null;
  stopLiveSubscription?.();
  stopLiveSubscription = null;
  latestNowPlaying = null;
  newestStoreStamp = 0;
}

function addNowPlayingListener(cb: NowPlayingListener): () => void {
  liveListeners.add(cb);
  if (latestNowPlaying) cb(latestNowPlaying, true);
  if (liveListeners.size === 1) startNowPlayingStore();
  return () => {
    liveListeners.delete(cb);
    if (liveListeners.size === 0) stopNowPlayingStore();
  };
}

/** Subscribe through the shared per-webview now-playing store. `initial` is
 * true for the snapshot replayed when a listener joins; consumers that only
 * react to playback changes can skip it instead of issuing their own command. */
export function subscribeNowPlaying(cb: NowPlayingListener): () => void {
  return addNowPlayingListener(cb);
}

/** Stable signature for everything pages usually render from a now-playing
 * snapshot except the continuously changing playback clock/event stamp. */
export function nowPlayingMetaSignature(n: NowPlaying): string {
  const { positionMs: _positionMs, updatedAtMs: _updatedAtMs, ...rest } = n;
  return JSON.stringify(rest);
}

/** Now-playing metadata without the per-tick position stream.
 *
 * Playback emits fresh positions several times a second. Pages that only
 * highlight the current row, status, source, or track metadata use this hook
 * so a 200ms clock update does not re-render their whole tree; seek/lyrics
 * components still subscribe to the full stream directly.
 */
export function useNowPlayingMeta(): NowPlaying | null {
  const [np, setNp] = useState<NowPlaying | null>(latestNowPlaying);

  useEffect(() => {
    const sig = { current: latestNowPlaying ? nowPlayingMetaSignature(latestNowPlaying) : "" };
    return addNowPlayingListener((n) => {
      const next = nowPlayingMetaSignature(n);
      if (next === sig.current) return;
      sig.current = next;
      setNp(n);
    });
  }, []);

  return np;
}

/** Full now-playing stream for small position-sensitive widgets. Keep this
 * out of large page components: every playback tick intentionally re-renders
 * the subscriber, so only lyric/seek/video pieces should use it. */
export function useNowPlayingLive(): NowPlaying | null {
  const [np, setNp] = useState<NowPlaying | null>(latestNowPlaying);

  useEffect(() => addNowPlayingListener(setNp), []);

  return np;
}
