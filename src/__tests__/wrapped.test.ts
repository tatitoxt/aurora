import { beforeAll, describe, expect, it, vi } from "vitest";
import { monthLabel, wrappedModel } from "../wrapped";
import type { Wrapped } from "../bridge";
import { canonicalLocale, formatDuration } from "../lib";
import { loadLocale } from "../i18n";

const base: Wrapped = {
  month: "2026-01",
  totalMs: 3_600_000,
  plays: 12,
  uniqueTracks: 8,
  uniqueArtists: 3,
  streakDays: 4,
  bestDay: { date: "2026-01-12", plays: 5, ms: 900_000 },
  topTracks: [{ name: "Aurora", sub: "Violet Sector", plays: 6, ms: 1_500_000 }],
  topArtists: [{ name: "Violet Sector", sub: "", plays: 9, ms: 2_000_000 }],
};

beforeAll(async () => {
  await loadLocale("es");
});

describe("monthLabel", () => {
  it("maps YYYY-MM to a readable month", () => {
    expect(monthLabel("2026-01")).toBe("January 2026");
    expect(monthLabel("2025-12")).toBe("December 2025");
  });
  it("falls back on malformed input", () => {
    expect(monthLabel("nope")).toBe("nope");
  });
  it("keeps the UTC month in western time zones", () => {
    vi.stubEnv("TZ", "America/Argentina/Buenos_Aires");
    try {
      expect(monthLabel("2026-01")).toBe("January 2026");
    } finally {
      vi.unstubAllEnvs();
    }
  });
  it("accepts underscore locales and falls back for invalid ones", () => {
    expect(canonicalLocale("es_ES")).toBe("es-ES");
    expect(formatDuration(65_000, "es_ES")).toBe("1 min");
    expect(formatDuration(3_600_000, "!!")).toBe("1 hr");
  });
});

describe("wrappedModel", () => {
  it("formats the hero numbers", () => {
    const m = wrappedModel(base);
    expect(m.headline).toBe("January 2026 in music");
    expect(m.minutes).toBe("1 hr");
    expect(m.plays).toBe("12 plays");
    expect(m.streak).toBe("4 days in a row");
    expect(m.unique).toBe("8 tracks · 3 artists");
    expect(m.topTrack).toBe("Aurora · Violet Sector");
    expect(m.topArtist).toBe("Violet Sector");
    expect(m.bestDay).toBe("2026-01-12 · 5 plays");
  });
  it("handles an empty month", () => {
    const m = wrappedModel({
      ...base,
      plays: 0,
      totalMs: 0,
      streakDays: 0,
      bestDay: null,
      topTracks: [],
      topArtists: [],
    });
    expect(m.minutes).toBe("0 sec");
    expect(m.streak).toBe("-");
    expect(m.topTrack).toBe("-");
    expect(m.bestDay).toBe("-");
  });
  it("localizes month and model text", () => {
    expect(monthLabel("2026-01", "es")).toBe("enero de 2026");
    const m = wrappedModel({ ...base, plays: 1, uniqueTracks: 1, uniqueArtists: 1 }, "es");
    expect(m.headline).toBe("enero de 2026 en música");
    expect(m.plays).toBe("1 reproducción");
    expect(m.unique).toBe("1 tema · 1 artista");
  });
  it("singularizes one play and one streak day", () => {
    const m = wrappedModel({ ...base, plays: 1, streakDays: 1 });
    expect(m.plays).toBe("1 play");
    expect(m.streak).toBe("1 day");
  });
});
