import { describe, expect, it } from "vitest";
import type { NowPlaying } from "../bridge";
import { nowPlayingMetaSignature } from "../useNowPlayingMeta";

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
