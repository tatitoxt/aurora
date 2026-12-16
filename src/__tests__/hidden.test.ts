import { beforeEach, describe, expect, it } from "vitest";
import {
  filterHidden,
  hiddenPaths,
  isHidden,
  normalizePath,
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

describe("normalizePath", () => {
  it("resolves dot components in absolute paths", () => {
    expect(normalizePath("/lists/../music/x.mp3")).toBe("/music/x.mp3");
    expect(normalizePath("/a/./b/../c.mp3")).toBe("/a/c.mp3");
  });

  it("preserves unresolvable leading parents of relative paths", () => {
    expect(normalizePath("../Music/x.mp3")).toBe("../Music/x.mp3");
    expect(normalizePath("a/../../b.mp3")).toBe("../b.mp3");
  });

  it("clamps parents escaping an absolute root", () => {
    expect(normalizePath("/../../etc/x.mp3")).toBe("/etc/x.mp3");
  });

  it("canonicalizes windows separators for cross-spelling keys", () => {
    expect(normalizePath("C:/music/x.mp3")).toBe(normalizePath("C:\\music\\x.mp3"));
  });

  it("keeps windows drives and separators", () => {
    expect(normalizePath("C:\\lists\\..\\music\\x.mp3")).toBe("C:/music/x.mp3");
  });
});

describe("hiding through path aliases", () => {
  it("a playlist ../ alias hides the scan path too", () => {
    toggleHidden("/lists/../music/x.mp3");
    expect(isHidden("/music/x.mp3")).toBe(true);
    const items = [{ path: "/music/x.mp3" }, { path: "/music/y.mp3" }];
    expect(filterHidden(items, hiddenPaths()).map((i) => i.path)).toEqual([
      "/music/y.mp3",
    ]);
  });

  it("unhide through the scan path clears a playlist-hidden entry", () => {
    toggleHidden("/lists/../music/x.mp3");
    unhide("/music/x.mp3");
    expect(isHidden("/lists/../music/x.mp3")).toBe(false);
  });
});
