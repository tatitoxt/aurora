import { useEffect, useState } from "react";
import { bridge, subscribe, type NowPlaying } from "./bridge";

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
  const [np, setNp] = useState<NowPlaying | null>(null);

  useEffect(() => {
    const sig = { current: "" };
    const apply = (n: NowPlaying) => {
      const next = nowPlayingMetaSignature(n);
      if (next === sig.current) return;
      sig.current = next;
      setNp(n);
    };
    void bridge.getNowPlaying().then(apply).catch(() => {});
    return subscribe<NowPlaying>("now-playing", apply);
  }, []);

  return np;
}
