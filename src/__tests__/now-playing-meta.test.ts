import { act, render, renderHook, screen, waitFor } from "@testing-library/react";
import { createElement, useLayoutEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bridge, type NowPlaying } from "../bridge";
import {
  nowPlayingMetaSignature,
  publishNowPlayingForTest,
  subscribeNowPlaying,
  useNowPlayingLive,
  useNowPlayingMeta,
} from "../useNowPlayingMeta";

const base: NowPlaying = {
  track: {
    id: "track-1",
    title: "Song",
    artist: "Artist",
    album: "Album",
    artworkUrl: "https://example.com/art.jpg",
    durationMs: 200_000,
  },
  status: "playing",
  positionMs: 10_000,
  playbackRate: 1,
  progressing: true,
  source: "local",
  updatedAtMs: 1_000,
};

describe("nowPlayingMetaSignature", () => {
  it("ignores the playback clock and event stamp", () => {
    const later: NowPlaying = { ...base, positionMs: 10_200, updatedAtMs: 1_200 };
    expect(nowPlayingMetaSignature(later)).toBe(nowPlayingMetaSignature(base));
  });

  it("changes for rendered metadata and playback state", () => {
    expect(nowPlayingMetaSignature({ ...base, status: "paused" })).not.toBe(
      nowPlayingMetaSignature(base),
    );
    expect(
      nowPlayingMetaSignature({
        ...base,
        track: { ...base.track!, artworkUrl: "https://example.com/new.jpg" },
      }),
    ).not.toBe(nowPlayingMetaSignature(base));
  });
});

describe("useNowPlayingMeta", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("replays a snapshot published between the first render and effect", () => {
    // Keep the shared store active, then land a snapshot in a layout effect:
    // layout effects run before the passive effect that subscribes this hook.
    vi.spyOn(bridge, "getNowPlaying").mockImplementation(() => new Promise(() => {}));
    const off = subscribeNowPlaying(() => {});

    function Probe() {
      const np = useNowPlayingMeta();
      useLayoutEffect(() => {
        publishNowPlayingForTest(base, true);
      }, []);
      return createElement("div", null, np?.track ? "has-track" : "nothing");
    }

    const view = render(createElement(Probe));
    try {
      expect(screen.getByText("has-track")).toBeInTheDocument();
    } finally {
      view.unmount();
      off();
    }
  });

  it("shares one backend snapshot across meta and live consumers", async () => {
    const spy = vi.spyOn(bridge, "getNowPlaying");
    const { unmount } = renderHook(() => {
      useNowPlayingMeta();
      useNowPlayingLive();
    });

    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    unmount();
  });

  it("retries a transient cold-start initial snapshot failure", async () => {
    const spy = vi
      .spyOn(bridge, "getNowPlaying")
      .mockRejectedValueOnce(new Error("IPC handler not ready"));
    const off = subscribeNowPlaying(() => {});

    await waitFor(() => expect(spy).toHaveBeenCalledTimes(2), { timeout: 1_000 });
    off();
  });

  it("marks the shared snapshot as initial and stream updates as live", async () => {
    vi.spyOn(bridge, "getNowPlaying").mockResolvedValue({
      ...base,
      status: "paused",
      updatedAtMs: 50,
    });
    const seen: boolean[] = [];
    const off = subscribeNowPlaying((_n, initial) => {
      seen.push(initial);
    });

    await waitFor(() => expect(seen).toContain(true));
    await waitFor(() => expect(seen).toContain(false), { timeout: 1_000 });
    off();
  });

  it("ignores an initial snapshot delivered after a newer event", async () => {
    let resolveInitial!: (np: NowPlaying) => void;
    vi.spyOn(bridge, "getNowPlaying").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveInitial = resolve;
        }),
    );

    const { result, unmount } = renderHook(() => useNowPlayingMeta());
    await waitFor(() => expect(result.current?.status).toBe("playing"));
    const freshStamp = result.current!.updatedAtMs;

    await act(async () => {
      resolveInitial({ ...base, status: "paused", updatedAtMs: freshStamp - 1 });
    });

    expect(result.current?.status).toBe("playing");
    unmount();
  });
});
