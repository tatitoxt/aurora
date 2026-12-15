import { useEffect, useState } from "react";
import { bridge, subscribe, type ExtStatus } from "./bridge";

/** Current browser-extension status: explicit initial snapshot followed by
 * backend invalidation events, with no fixed polling loop. */
export function useExtStatus(active = true): ExtStatus | null {
  const [status, setStatus] = useState<ExtStatus | null>(null);

  useEffect(() => {
    if (!active) {
      setStatus(null);
      return;
    }
    let live = true;
    const apply = (next: ExtStatus | null) => {
      if (live) setStatus(next);
    };
    const off = subscribe<ExtStatus | null>("ext-status", apply);
    void bridge.getExtStatus().then(apply).catch(() => apply(null));
    return () => {
      live = false;
      off();
    };
  }, [active]);

  return status;
}
