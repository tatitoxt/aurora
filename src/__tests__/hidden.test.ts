import { beforeEach, describe, expect, it } from "vitest";
import {
  filterHidden,
  hiddenPaths,
  isHidden,
  toggleHidden,
  unhide,
} from "../hidden";

const KEY = "noctbeat-hidden-tracks";

beforeEach(() => {
  // Reset the module-level store by unhiding everything it persisted.
  for (const p of hiddenPaths()) unhide(p);
  localStorage.removeItem(KEY);
});

describe("hidden tracks store", () => {
  it("hides and unhides a path", () => {
    expect(isHidden("/a.mp3")).toBe(false);
    expect(toggleHidden("/a.mp3")).toBe(true);
    expect(isHidden("/a.mp3")).toBe(true);
    expect(toggleHidden("/a.mp3")).toBe(false);
    expect(isHidden("/a.mp3")).toBe(false);
  });

  it("persists hidden paths to localStorage", () => {
    toggleHidden("/a.mp3");
    toggleHidden("/b.mp3");
    expect(JSON.parse(localStorage.getItem(KEY) ?? "[]")).toEqual(
      expect.arrayContaining(["/a.mp3", "/b.mp3"]),
    );
  });

  it("hiddenPaths returns a snapshot copy, not live state", () => {
    toggleHidden("/a.mp3");
    const snap = hiddenPaths();
    toggleHidden("/b.mp3");
    expect(snap.has("/b.mp3")).toBe(false);
    expect(hiddenPaths().has("/b.mp3")).toBe(true);
  });

  it("unhide is a no-op for paths that are not hidden", () => {
    toggleHidden("/a.mp3");
    unhide("/never-hidden.mp3");
    expect(isHidden("/a.mp3")).toBe(true);
  });
});

describe("filterHidden", () => {
  it("drops hidden items and keeps the rest in order", () => {
    const items = [
      { path: "/a.mp3", x: 1 },
      { path: "/b.mp3", x: 2 },
      { path: "/c.mp3", x: 3 },
    ];
    toggleHidden("/b.mp3");
    expect(filterHidden(items, hiddenPaths()).map((i) => i.x)).toEqual([1, 3]);
  });
});
