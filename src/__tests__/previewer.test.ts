import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import { previewingUrl, stopPreview, togglePreview } from "../pages/browse/previewer";

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("catalog previews", () => {
  beforeEach(() => {
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  });

  afterEach(() => {
    stopPreview();
    vi.restoreAllMocks();
  });

  it("clears the playing state when playback is rejected", async () => {
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockRejectedValue(new Error("autoplay blocked"));
    togglePreview("https://example.com/a.m4a");
    expect(previewingUrl()).toBe("https://example.com/a.m4a");
    await Promise.resolve();
    await Promise.resolve();
    expect(play).toHaveBeenCalled();
    expect(previewingUrl()).toBeNull();
  });

  it("clears the playing state when playback throws synchronously", () => {
    vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(() => {
      throw new Error("unsupported media");
    });
    togglePreview("https://example.com/a.m4a");
    expect(previewingUrl()).toBeNull();
  });

  it("does not let a stale rejection clear a newer preview", async () => {
    const plays: ReturnType<typeof deferred<void>>[] = [];
    vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(() => {
      const d = deferred<void>();
      plays.push(d);
      return d.promise;
    });
    togglePreview("https://example.com/a.m4a");
    togglePreview("https://example.com/b.m4a");
    plays[0].reject(new Error("autoplay blocked"));
    await Promise.resolve();
    await Promise.resolve();
    expect(previewingUrl()).toBe("https://example.com/b.m4a");
    plays[1].resolve();
  });
});
