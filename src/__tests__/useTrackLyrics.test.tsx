import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bridge, type LrcLine } from "../bridge";
import { useTrackLyrics } from "../useTrackLyrics";

afterEach(() => vi.restoreAllMocks());

describe("useTrackLyrics", () => {
  it("clears old lyrics and ignores a response that arrives after the track changed", async () => {
    const pending: Array<(lines: LrcLine[]) => void> = [];
    vi.spyOn(bridge, "getLyrics").mockImplementation(
      () => new Promise((resolve) => pending.push(resolve)),
    );

    const { result, rerender } = renderHook(
      ({ trackKey }: { trackKey: string }) => useTrackLyrics(trackKey),
      { initialProps: { trackKey: "first" } },
    );

    rerender({ trackKey: "second" });
    expect(result.current).toBeNull();

    const second = [{ atMs: 0, text: "second track" }];
    await act(async () => pending[1](second));
    await waitFor(() => expect(result.current).toEqual(second));

    await act(async () => pending[0]([{ atMs: 0, text: "stale first track" }]));
    expect(result.current).toEqual(second);
  });

  it("does not request lyrics while disabled", () => {
    const request = vi.spyOn(bridge, "getLyrics");
    const { result } = renderHook(() => useTrackLyrics("track", false));
    expect(result.current).toBeNull();
    expect(request).not.toHaveBeenCalled();
  });
});
