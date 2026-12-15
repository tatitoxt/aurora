import { useEffect, useState } from "react";
import { artSrc } from "./bridge";
import { useNowPlayingMeta } from "./useNowPlayingMeta";

function Backdrop({ src }: { src: string }) {
  return (
    <div className="artbg" aria-hidden="true">
      {src && <img src={src} alt="" />}
    </div>
  );
}

function LiveArtBackdrop() {
  const np = useNowPlayingMeta();
  const url = np?.track?.artworkUrl;
  const [src, setSrc] = useState("");
  useEffect(() => {
    if (!url) return setSrc("");
    let live = true;
    void artSrc(url).then((s) => live && setSrc(s));
    return () => {
      live = false;
    };
  }, [url]);
  return <Backdrop src={src} />;
}

/** Blurred now-playing artwork behind a page, so secondary views sit on the
 * song's colors (iBaila-style) instead of a flat grey panel. One static
 * image; the blur is composited once, so it costs no per-frame CPU. */
export default function ArtBackdrop({ src: fixed }: { src?: string } = {}) {
  if (fixed) return <Backdrop src={fixed} />;
  return <LiveArtBackdrop />;
}
