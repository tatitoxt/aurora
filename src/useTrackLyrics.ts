import { useEffect, useState } from "react";
import { bridge, type LrcLine } from "./bridge";

/** Load lyrics for the current track and ignore responses from older tracks. */
export function useTrackLyrics(trackKey: string | null, enabled = true) {
  const [lyrics, setLyrics] = useState<LrcLine[] | null>(null);

  useEffect(() => {
    let current = true;
    setLyrics(null);
    if (!trackKey || !enabled) {
      return () => {
        current = false;
      };
    }

    void bridge
      .getLyrics()
      .then((next) => {
        if (current) setLyrics(next);
      })
      .catch(() => {
        if (current) setLyrics(null);
      });

    return () => {
      current = false;
    };
  }, [trackKey, enabled]);

  return lyrics;
}
