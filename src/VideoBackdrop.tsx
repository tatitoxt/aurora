import { type CSSProperties, useEffect, useRef, useState } from "react";
import { onPreviewVolume, previewVolumeNow } from "./bridge";
import { useT } from "./i18n";

/** Music-video backdrop for karaoke mode: plays the resolved stream muted and
 * blurred behind the lyrics, kept in sync with the track position. When the
 * resolved URL is a YouTube embed (browser preview only — the desktop app
 * resolves direct streams), it renders an iframe driven over postMessage so
 * the real videoclip plays with audio. */
export function VideoBackdrop({
  url,
  posMs,
  playing,
  cls = "kbg__video",
  readyCls = "kbg__video--ready",
  audible = false,
}: {
  url: string;
  posMs: number;
  playing: boolean;
  /** Element class set — defaults match the karaoke backdrop styles; the
   * stage passes its own ("fs__video"/"fs__cvid"). */
  cls?: string;
  readyCls?: string;
  /** Only ONE mounted embed may own the audio, or overlapping players
   * double the song (main stage backdrop sets this; covers/HUD stay muted). */
  audible?: boolean;
}) {
  const isEmbed = /youtube(-nocookie)?\.com\/embed\//.test(url);
  if (isEmbed)
    return (
      <EmbedBackdrop
        key={url}
        url={url}
        posMs={posMs}
        playing={playing}
        cls={cls}
        readyCls={readyCls}
        audible={audible}
      />
    );
  return <FileBackdrop key={url} url={url} posMs={posMs} playing={playing} cls={cls} readyCls={readyCls} />;
}

function FileBackdrop({
  url,
  posMs,
  playing,
  cls,
  readyCls,
}: {
  url: string;
  posMs: number;
  playing: boolean;
  cls: string;
  readyCls: string;
}) {
  const ref = useRef<HTMLVideoElement>(null);
  const [ready, setReady] = useState(false);

  useEffect(() => {
    const v = ref.current;
    if (!v) return;
    if (playing) void v.play().catch(() => {});
    else v.pause();
  }, [playing, url]);

  useEffect(() => {
    const v = ref.current;
    if (!v || !ready) return;
    const vt = v.duration;
    if (!vt) return;
    // The element loops, so a clip shorter than the song wraps with it.
    const target = posMs / 1000 < vt ? posMs / 1000 : (posMs / 1000) % vt;
    if (Math.abs(v.currentTime - target) > 0.6) v.currentTime = target;
  }, [posMs, ready]);

  return (
    <video
      ref={ref}
      className={`${cls} ${ready ? readyCls : ""}`}
      src={url}
      muted
      playsInline
      /* if the clip is shorter than the song it replays instead of
       * freezing on the last frame (demo clips are a few seconds). */
      loop
      onCanPlay={() => setReady(true)}
      onError={() => setReady(false)}
    />
  );
}

/* YouTube flashes transient transport feedback (central play/pause, spinner)
 * inside even a controls=0 embed. Keep the iframe behind the artwork fallback
 * until playback has been stable long enough for that chrome to disappear. */
export const EMBED_OVERLAY_SETTLE_MS = 4200;

/** Scale needed for a 16:9 embed to cover a container, accounting for the
 * letterboxing inside the iframe itself. Wide containers already overflow
 * horizontally, so they need no extra scale; portrait containers need much
 * more than the old fixed 1.6 crop. */
export function embedCoverScale(width: number, height: number) {
  if (width <= 0 || height <= 0) return 1;
  return Math.max(1, 16 / 9 / (width / height));
}

function EmbedBackdrop({
  url,
  posMs,
  playing,
  cls,
  readyCls,
  audible,
}: {
  url: string;
  posMs: number;
  playing: boolean;
  cls: string;
  readyCls: string;
  audible: boolean;
}) {
  const t = useT();
  const ref = useRef<HTMLIFrameElement>(null);
  // Track where the embed should be: posMs ticks with the track, and we only
  // re-seek when it jumps (a real scrub), not on every poll.
  const sync = useRef({ pos: 0, at: 0 });
  const unmuted = useRef(false);
  const [loaded, setLoaded] = useState(false);
  const [coverScale, setCoverScale] = useState(1.6);
  // Hidden until YouTube has been playing long enough for its transient
  // transport feedback to disappear; non-playing states always show the
  // artwork fallback instead of the embed's play button or spinner.
  const [live, setLive] = useState(false);
  const liveTimer = useRef<number | null>(null);
  const started = useRef(false);

  const clearLiveTimer = () => {
    if (liveTimer.current !== null) {
      window.clearTimeout(liveTimer.current);
      liveTimer.current = null;
    }
  };

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => {
      const next = embedCoverScale(el.offsetWidth, el.offsetHeight);
      setCoverScale((prev) => (Math.abs(prev - next) < 0.01 ? prev : next));
    };
    update();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const origin = new URL(url).origin;
    const on = (e: MessageEvent) => {
      if (
        e.source !== ref.current?.contentWindow ||
        e.origin !== origin ||
        typeof e.data !== "string"
      )
        return;
      try {
        const d = JSON.parse(e.data);
        if (d.event === "onError") {
          clearLiveTimer();
          setLive(false);
        }
        const st = d.event === "onStateChange" ? d.info : d.info?.playerState;
        if (st === 1) {
          started.current = true;
          if (liveTimer.current === null) {
            liveTimer.current = window.setTimeout(() => {
              liveTimer.current = null;
              setLive(true);
            }, EMBED_OVERLAY_SETTLE_MS);
          }
          if (audible && !unmuted.current && navigator.userActivation?.hasBeenActive) {
            unmuted.current = true;
            cmd("unMute");
            cmd("setVolume", [Math.round(previewVolumeNow() * 100)]);
          }
        } else if (typeof st === "number") {
          clearLiveTimer();
          setLive(false);
        }
      } catch {
        /* not a player message */
      }
    };
    window.addEventListener("message", on);
    return () => {
      clearLiveTimer();
      window.removeEventListener("message", on);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url]);
  const posRef = useRef(posMs);
  posRef.current = posMs;

  const cmd = (func: string, args: unknown[] = []) =>
    ref.current?.contentWindow?.postMessage(
      JSON.stringify({ event: "command", func, args }),
      "*",
    );

  useEffect(() => {
    if (!loaded) return;
    sync.current = { pos: posMs, at: Date.now() };
    if (!playing) {
      clearLiveTimer();
      setLive(false);
      cmd("pauseVideo");
      return;
    }
    // The YouTube player ignores commands until its API is up — retry a few
    // times after the iframe loads so the clip actually starts on its own.
    // The initial seek lands it at the track position, not at second zero.
    const kick = () => {
      ref.current?.contentWindow?.postMessage(JSON.stringify({ event: "listening", id: 1, channel: "widget" }), "*");
      cmd("addEventListener", ["onStateChange"]);
      cmd("addEventListener", ["onError"]);
      cmd("seekTo", [posRef.current / 1000, true]);
      // Unmuting autoplay before a user gesture makes Chromium pause the
      // video: keep the backdrop moving silently until the page was clicked.
      if (audible && navigator.userActivation?.hasBeenActive) {
        cmd("unMute");
        if (started.current) unmuted.current = true;
      }
      if (audible) cmd("setVolume", [Math.round(previewVolumeNow() * 100)]);
      cmd("playVideo");
    };
    // The first kick runs even on resume (pause → play); the retries exist
    // only to land autoplay, so they stop once the player reports playing.
    kick();
    const timers = [600, 1400, 2400, 3600].map((ms) =>
      setTimeout(() => {
        if (!started.current) kick();
      }, ms),
    );
    return () => timers.forEach(clearTimeout);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playing, url, loaded, audible]);

  // The stage volume slider must reach the embed — follow preview volume.
  useEffect(() => {
    if (!loaded || !audible) return;
    return onPreviewVolume((v) => cmd("setVolume", [Math.round(v * 100)]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loaded, audible]);

  // If autoplay landed before any interaction the embed stays muted; the
  // first gesture anywhere on the page finally arms the audio.
  useEffect(() => {
    if (!audible || unmuted.current) return;
    const unmute = () => {
      if (unmuted.current) return;
      cmd("unMute");
      cmd("setVolume", [Math.round(previewVolumeNow() * 100)]);
      // Only spent when the player already reports playing — an early
      // gesture's unMute can be dropped by a not-ready API, so gestures
      // keep retrying until the embed is live.
      if (started.current) unmuted.current = true;
    };
    window.addEventListener("pointerdown", unmute);
    window.addEventListener("keydown", unmute);
    return () => {
      window.removeEventListener("pointerdown", unmute);
      window.removeEventListener("keydown", unmute);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [audible, loaded, playing]);

  useEffect(() => {
    const expected = sync.current.pos + (playing ? Date.now() - sync.current.at : 0);
    if (Math.abs(posMs - expected) > 800) {
      cmd("seekTo", [posMs / 1000, true]);
      sync.current = { pos: posMs, at: Date.now() };
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [posMs]);

  return (
    <iframe
      ref={ref}
      className={`${cls} ${live ? readyCls : ""} kbg__embed`}
      /* autoplay muted: always allowed, so the videoclip is moving as soon
       * as it loads; we unMute via the API once the player is up. */
      src={`${url}&autoplay=1&mute=1`}
      onLoad={() => setLoaded(true)}
      title={t("vid.videoclip")}
      allow="autoplay; encrypted-media; picture-in-picture"
      allowFullScreen={false}
      /* The iframe must not eat the stage's clicks (seek, covers, pill). */
      style={{
        pointerEvents: "none",
        border: "none",
        opacity: live ? 1 : 0,
        transition: "opacity .6s",
        "--embed-cover-scale": coverScale.toFixed(3),
      } as CSSProperties}
    />
  );
}
