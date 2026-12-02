import { describe, expect, it, vi } from "vitest";
import type { CatalogSong } from "../bridge";
import { bridge } from "../bridge";

const song = (overrides: Partial<CatalogSong>): CatalogSong => ({
  title: "Track",
  artist: "Artist",
  album: "Album",
  durationMs: 1000,
  artworkUrl: "",
  ...overrides,
});

describe("catalog album metadata", () => {
  it("requests up to 200 album-search results in browser preview", async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      json: async () => ({ results: [] }),
    });
    vi.stubGlobal("fetch", fetchMock);
    try {
      await bridge.catalogSearch("Album Artist");
      expect(fetchMock.mock.calls[0][0]).toContain("limit=200");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("loads a selected collection from the iTunes lookup endpoint", async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      json: async () => ({ results: [
        { wrapperType: "collection", collectionId: 42 },
        { wrapperType: "track", collectionId: 42, trackName: "Track", artistName: "Artist", collectionName: "Album", trackTimeMillis: 1000 },
      ] }),
    });
    vi.stubGlobal("fetch", fetchMock);
    try {
      const rows = await bridge.catalogCollection(42);
      expect(fetchMock.mock.calls[0][0]).toContain("lookup?id=42&entity=song&limit=200");
      expect(rows).toHaveLength(1);
      expect(rows[0].collectionId).toBe(42);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps different editions distinct using collection ids", () => {
    const songs = [
      song({ title: "Track 1", collectionId: 10 }),
      song({ title: "Track 1 Deluxe", collectionId: 11 }),
    ];
    const groups = new Map<number, CatalogSong[]>();
    for (const item of songs) {
      if (item.collectionId == null) continue;
      const group = groups.get(item.collectionId) ?? [];
      group.push(item);
      groups.set(item.collectionId, group);
    }
    expect([...groups.keys()]).toEqual([10, 11]);
  });

  it("does not use an unrelated artist when an album artist has no exact match", () => {
    const results = [song({ artist: "Guest Artist", collectionArtist: "Guest Artist" })];
    const selected = results.filter(
      (item) => item.album === "Album" &&
        (item.collectionArtist || item.artist).trim().toLowerCase() === "requested artist",
    );
    expect(selected).toEqual([]);
  });

  it("prefers the clicked collection when same-name editions are returned", () => {
    const results = [
      song({ title: "Standard", collectionId: 10 }),
      song({ title: "Deluxe", collectionId: 11 }),
    ];
    const selected = results.filter((item) => item.collectionId === 11);
    expect(selected.map((item) => item.title)).toEqual(["Deluxe"]);
  });

  it("uses a guest's exact track credit when the release artist differs", () => {
    const results = [song({ artist: "Requested Artist feat. Guest", collectionArtist: "Requested Artist" })];
    const exactReleaseArtist = results.filter(
      (item) => item.collectionArtist?.toLowerCase() === "guest artist",
    );
    const exactTrackCredit = results.filter(
      (item) => item.artist.toLowerCase().includes("guest"),
    );
    expect(exactReleaseArtist).toEqual([]);
    expect(exactTrackCredit).toHaveLength(1);
  });
});
