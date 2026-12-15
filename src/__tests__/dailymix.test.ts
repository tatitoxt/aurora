import { describe, expect, it } from "vitest";
import { buildDailyMixes, mixDateKey } from "../dailymix";
import type { QueueItem, Stats } from "../bridge";

function item(id: string, artist: string): QueueItem {
  return {
    path: `/music/${id}.mp3`,
    track: {
      id,
      title: `Song ${id}`,
      artist,
      album: "",
      durationMs: 180_000,
      artworkUrl: "",
    } as QueueItem["track"],
  };
}

function library(): QueueItem[] {
  const out: QueueItem[] = [];
  for (let i = 0; i < 6; i++) out.push(item(`a${i}`, "Alpha"));
  for (let i = 0; i < 4; i++) out.push(item(`b${i}`, "Beta"));
  for (let i = 0; i < 3; i++) out.push(item(`g${i}`, "Gamma"));
  out.push(item("u0", "Unknown artist"));
  return out;
}

const stats = {
  totalMs: 0,
  plays: 0,
  topTracks: [],
  topArtists: [
    { name: "Alpha", sub: "", plays: 10, ms: 0 },
    { name: "Beta", sub: "", plays: 8, ms: 0 },
    { name: "Gamma", sub: "", plays: 5, ms: 0 },
  ],
  days: [],
} as Stats;

describe("buildDailyMixes", () => {
  it("seeds one mix per top artist", () => {
    const mixes = buildDailyMixes(library(), stats, "2026-12-15");
    expect(mixes).toHaveLength(3);
    expect(mixes[0].artists[0]).toBe("Alpha");
    expect(mixes[1].artists[0]).toBe("Beta");
    expect(mixes.map((m) => m.n)).toEqual([1, 2, 3]);
  });

  it("is deterministic within a day and rotates the next day", () => {
    const a = buildDailyMixes(library(), stats, "2026-12-15");
    const b = buildDailyMixes(library(), stats, "2026-12-15");
    const c = buildDailyMixes(library(), stats, "2026-12-16");
    expect(a[0].tracks.map((t) => t.path)).toEqual(b[0].tracks.map((t) => t.path));
    expect(a[0].tracks.map((t) => t.path)).not.toEqual(c[0].tracks.map((t) => t.path));
  });

  it("anchors the mix on the seed artist's own tracks", () => {
    const mixes = buildDailyMixes(library(), stats, "2026-12-15");
    const alpha = mixes[0];
    const own = alpha.tracks.filter((t) => t.track.artist === "Alpha");
    expect(own.length).toBe(6);
    expect(alpha.tracks.length).toBeLessThanOrEqual(40);
  });

  it("never lets filler outnumber the seed artist", () => {
    const items: QueueItem[] = [];
    for (let i = 0; i < 4; i++) items.push(item(`s${i}`, "Seed"));
    for (let i = 0; i < 12; i++) items.push(item(`o${i}`, "Other"));
    for (let i = 0; i < 6; i++) items.push(item(`t${i}`, "Third"));
    const st = {
      ...stats,
      topArtists: [{ name: "Seed", sub: "", plays: 9, ms: 0 }],
    } as Stats;
    const [mix] = buildDailyMixes(items, st, "2026-12-15");
    const own = mix.tracks.filter((tr) => tr.track.artist === "Seed").length;
    expect(own).toBe(4);
    expect(mix.tracks.length - own).toBeLessThanOrEqual(own);
    // Diverse filler: no single other artist forms a majority bloc either.
    const other = mix.tracks.filter((tr) => tr.track.artist === "Other").length;
    expect(other).toBeLessThanOrEqual(own);
  });

  it("never seeds or fills mixes with untagged files", () => {
    const mixes = buildDailyMixes(library(), stats, "2026-12-15");
    for (const m of mixes) {
      expect(m.tracks.every((t) => t.track.artist !== "Unknown artist")).toBe(true);
    }
  });

  it("falls back to library track counts without history", () => {
    const mixes = buildDailyMixes(library(), null, "2026-12-15");
    expect(mixes[0].artists[0]).toBe("Alpha");
    expect(mixes).toHaveLength(3);
  });

  it("returns nothing for an empty library", () => {
    expect(buildDailyMixes([], stats, "2026-12-15")).toEqual([]);
  });

  it("caps the number of mixes", () => {
    const items: QueueItem[] = [];
    const top = [];
    for (let a = 0; a < 8; a++) {
      for (let i = 0; i < 2; i++) items.push(item(`x${a}-${i}`, `Artist${a}`));
      top.push({ name: `Artist${a}`, sub: "", plays: 10 - a, ms: 0 });
    }
    const mixes = buildDailyMixes(items, { ...stats, topArtists: top }, "2026-12-15");
    expect(mixes).toHaveLength(4);
  });
});

describe("mixDateKey", () => {
  it("uses the local calendar day", () => {
    expect(mixDateKey(new Date(2026, 11, 15, 23, 59))).toBe("2026-12-15");
    expect(mixDateKey(new Date(2026, 0, 5, 0, 1))).toBe("2026-01-05");
  });
});
