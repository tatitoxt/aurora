import { beforeEach, describe, expect, it, vi } from "vitest";
import source from "../../extension/content.js?raw";

type ContentApi = {
  collect: () => { playing: boolean; progressing: boolean; endedAt: number };
  run: (cmd: string) => void;
  mediaEl: () => HTMLMediaElement | null;
  reportPlaybackEvent: (ev: { target: EventTarget; type: string }) => void;
};

function loadContent(): ContentApi {
  return new Function(`${source}; return { collect, mediaEl, reportPlaybackEvent, run };`)() as ContentApi;
}

function media(
  tag: "audio" | "video",
  state: {
    paused?: boolean;
    ended?: boolean;
    currentTime?: number;
    duration?: number;
    readyState?: number;
    muted?: boolean;
    volume?: number;
    width?: number;
    height?: number;
  } = {},
): HTMLMediaElement {
  const el = document.createElement(tag) as HTMLMediaElement;
  Object.defineProperties(el, {
    paused: { configurable: true, value: state.paused ?? true },
    ended: { configurable: true, value: state.ended ?? false },
    currentTime: { configurable: true, value: state.currentTime ?? 0 },
    duration: { configurable: true, value: state.duration ?? 180 },
    readyState: { configurable: true, value: state.readyState ?? 4 },
    muted: { configurable: true, value: state.muted ?? false },
    volume: { configurable: true, value: state.volume ?? 1 },
  });
  el.getBoundingClientRect = () =>
    ({
      width: state.width ?? 0,
      height: state.height ?? 0,
      top: 0,
      right: state.width ?? 0,
      bottom: state.height ?? 0,
      left: 0,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }) as DOMRect;
  document.body.appendChild(el);
  return el;
}

describe("Noctbeat Bridge media selection", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    (globalThis as { __NOCTBEAT_TEST__?: boolean }).__NOCTBEAT_TEST__ = true;
  });

  it("uses the only media element", () => {
    const only = media("audio");
    const api = loadContent();
    expect(api.mediaEl()).toBe(only);
  });


  it("reports an ended element as inactive even when paused stays false", () => {
    media("audio", { paused: false, ended: true, currentTime: 180, duration: 180 });
    const api = loadContent();
    expect(api.collect().playing).toBe(false);
    expect(api.collect().progressing).toBe(false);
  });

  it("prefers the audible element over an earlier hidden preload node", () => {
    media("video", { width: 640, height: 360 });
    const audible = media("audio", { paused: false, currentTime: 12 });
    const api = loadContent();
    expect(api.mediaEl()).toBe(audible);
  });

  it("does not let a muted preview steal the timeline from audible playback", () => {
    const main = media("video", { paused: false, currentTime: 30, width: 640, height: 360 });
    const preview = media("video", { paused: false, muted: true, volume: 0, currentTime: 2 });
    const api = loadContent();
    api.reportPlaybackEvent({ target: preview, type: "playing" });
    expect(api.mediaEl()).toBe(main);
  });


  it("replays an ended element instead of pausing it again", () => {
    const ended = media("audio", { paused: false, ended: true, currentTime: 180, duration: 180 });
    const play = vi.fn(() => Promise.resolve());
    const pause = vi.fn();
    Object.defineProperties(ended, {
      play: { configurable: true, value: play },
      pause: { configurable: true, value: pause },
    });
    const api = loadContent();
    api.run("play-pause");
    expect(play).toHaveBeenCalledTimes(1);
    expect(pause).not.toHaveBeenCalled();
  });

  it("uses recent playback events to break ties while nothing is audible", () => {
    media("audio", { currentTime: 30 });
    const recent = media("audio", { currentTime: 2 });
    const api = loadContent();
    api.reportPlaybackEvent({ target: recent, type: "pause" });
    expect(api.mediaEl()).toBe(recent);
  });

  it("does not let a passive canplay event outrank playback-ready state", () => {
    const progressed = media("audio", { currentTime: 30 });
    const passive = media("audio");
    const api = loadContent();
    api.reportPlaybackEvent({ target: passive, type: "canplay" });
    expect(api.mediaEl()).toBe(progressed);
  });

  it("latches natural ends on audible elements into the payload", () => {
    const el = media("audio", { paused: true, ended: true, muted: false });
    const api = loadContent();
    const before = Date.now();
    api.reportPlaybackEvent({ target: el, type: "ended" });
    const endedAt = api.collect().endedAt;
    expect(endedAt).toBeGreaterThanOrEqual(before);
  });

  it("ignores ends on muted preview elements", () => {
    const el = media("audio", { paused: true, ended: true, muted: true });
    const api = loadContent();
    api.reportPlaybackEvent({ target: el, type: "ended" });
    expect(api.collect().endedAt).toBe(0);
  });
});
