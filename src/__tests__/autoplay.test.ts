import { describe, expect, it } from "vitest";
import { buildRadioQueue, enrichRadioSeed } from "../autoplay";
import type { QueueItem, Track } from "../bridge";

function track(title: string, artist: string): Track {
  return {
    id: `${artist}-${title}`,
    title,
    artist,
    album: "",
    artworkUrl: "",
    durationMs: 200_000,
  };
}

function item(title: string, artist: string): QueueItem {
  return { track: track(title, artist), path: `/${artist}/${title}.mp3` };
}

const rand = () => 0;

describe("buildRadioQueue", () => {
  it("never replays the ended track and skips recent tracks when fresh alternatives exist", () => {
    const ended = track("Ended", "Artist A");
    const radio = buildRadioQueue(
      [
        item("Ended", "Artist A"),
        item("Recent same", "Artist A"),
        item("Fresh same", "Artist A"),
        item("Recent other", "Artist B"),
        item("Fresh other", "Artist C"),
      ],
      ended,
      [
        { title: "Recent same", artist: "Artist A" },
        { title: "Recent other", artist: "Artist B" },
      ],
      rand,
    );

    expect(radio.map((it) => it.track.title).slice(0, 2)).toEqual(["Fresh same", "Fresh other"]);
    expect(radio.some((it) => it.track.title === "Ended")).toBe(false);
    expect(radio[radio.length - 1]?.track.title).toBe("Recent other");
  });

  it("keeps same-artist tracks ahead of other artists", () => {
    const radio = buildRadioQueue(
      [item("Other", "Artist B"), item("Same", "Artist A"), item("Ended", "Artist A")],
      track("Ended", "Artist A"),
      [],
      rand,
    );

    expect(radio[0].track.title).toBe("Same");
    expect(radio[1].track.title).toBe("Other");
  });

  it("uses listening affinity before the rest of the library without outranking the seed artist", () => {
    const radio = buildRadioQueue(
      [
        item("Ended", "Artist A"),
        item("Same", "Artist A"),
        item("Loved", "Artist B"),
        item("Other", "Artist C"),
      ],
      track("Ended", "Artist A"),
      [],
      rand,
      ["artist b"],
    );

    expect(radio.map((it) => it.track.title)).toEqual(["Same", "Loved", "Other"]);
  });

  it("does not treat an untagged seed as affinity for every untagged track", () => {
    const radio = buildRadioQueue(
      [item("Ended", "Unknown artist"), item("Untagged", "Unknown artist"), item("Known", "Artist C")],
      track("Ended", "Unknown artist"),
      [],
      rand,
    );

    expect(radio.map((it) => it.track.title)).toEqual(["Known", "Untagged"]);
  });

  it("does not treat the missing-artist sentinel as a shared favorite", () => {
    const items = [item("Ended", "Artist A"), item("Unknown", "Unknown artist"), item("Other", "Artist C")];
    const ended = track("Ended", "Artist A");
    const withoutPreference = buildRadioQueue(items, ended, [], rand).map((it) => it.track.title);
    const withSentinel = buildRadioQueue(items, ended, [], rand, ["Unknown artist"]).map(
      (it) => it.track.title,
    );

    expect(withSentinel).toEqual(withoutPreference);
  });

  it("keeps preferred artists ahead of other artists even among recently heard fallbacks", () => {
    const radio = buildRadioQueue(
      [item("Ended", "Artist A"), item("Loved", "Artist B"), item("Other", "Artist C")],
      track("Ended", "Artist A"),
      [
        { title: "Loved", artist: "Artist B" },
        { title: "Other", artist: "Artist C" },
      ],
      rand,
      ["Artist B"],
    );

    expect(radio.map((it) => it.track.title)).toEqual(["Loved", "Other"]);
  });

  it("falls back to older tracks rather than stopping in a small or heavily played library", () => {
    const radio = buildRadioQueue(
      [item("Ended", "Artist A"), item("Already heard", "Artist A")],
      track("Ended", "Artist A"),
      [{ title: "Already heard", artist: "Artist A" }],
      rand,
    );

    expect(radio.map((it) => it.track.title)).toEqual(["Already heard"]);
  });

  it("keeps distinct untagged files that share fallback metadata", () => {
    const first = item("Song", "Unknown artist");
    first.track.id = "/a/Song.mp3";
    first.path = "/a/Song.mp3";
    const second = item("Song", "Unknown artist");
    second.track.id = "/b/Song.mp3";
    second.path = "/b/Song.mp3";
    const radio = buildRadioQueue(
      [item("Ended", "Artist A"), first, second],
      track("Ended", "Artist A"),
      [],
      rand,
    );

    expect(radio).toHaveLength(2);
  });

  it("does not queue the same library entry twice", () => {
    const radio = buildRadioQueue(
      [
        item("Ended", "Artist A"),
        item("Copy", "Artist A"),
        item("Copy", "Artist A"),
      ],
      track("Ended", "Artist A"),
      [],
      rand,
    );

    expect(radio).toHaveLength(1);
  });

  it("returns no radio when the library only contains the ended track", () => {
    expect(
      buildRadioQueue([item("Ended", "Artist A")], track("Ended", "Artist A"), [], rand),
    ).toEqual([]);
  });
});

describe("enrichRadioSeed", () => {
  const lib = (path: string, artist: string) => ({
    path,
    track: { id: path, title: "Tagged", artist, album: "", artworkUrl: "", durationMs: 1000 },
  });
  const seed = (path: string, artist: string) => ({
    path,
    track: { id: path, title: "Playlist title", artist, album: "", artworkUrl: "", durationMs: 1000 },
  });

  it("keeps the library tags when they are real", () => {
    const out = enrichRadioSeed([lib("/a.mp3", "Gamma")], seed("/a.mp3", "Playlist Artist"));
    expect(out.track.artist).toBe("Gamma");
    expect(out.track.title).toBe("Tagged");
  });

  it("keeps the playlist artist when the file lacks one", () => {
    const out = enrichRadioSeed([lib("/a.mp3", "Unknown artist")], seed("/a.mp3", "Playlist Artist"));
    expect(out.track.artist).toBe("Playlist Artist");
  });

  it("keeps the playlist artist when the file tag is blank", () => {
    const out = enrichRadioSeed([lib("/a.mp3", "  ")], seed("/a.mp3", "Playlist Artist"));
    expect(out.track.artist).toBe("Playlist Artist");
  });

  it("returns the seed untouched when the library does not scan it", () => {
    const s = seed("/drop.mp3", "Dropped");
    expect(enrichRadioSeed([], s)).toBe(s);
  });
});
