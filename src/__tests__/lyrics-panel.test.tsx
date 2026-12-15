import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bridge } from "../bridge";
import LyricsPanel from "../pages/browse/LyricsPanel";

afterEach(() => vi.restoreAllMocks());

describe("LyricsPanel", () => {
  it("does not refetch lyrics when playback pauses", async () => {
    const lyrics = vi.spyOn(bridge, "getLyrics").mockResolvedValue([{ atMs: 0, text: "line one" }]);
    const { unmount } = render(<LyricsPanel close={() => {}} />);

    await waitFor(() => expect(screen.getByText("line one")).toBeInTheDocument());
    expect(lyrics).toHaveBeenCalledTimes(1);

    await act(async () => {
      await bridge.mediaControl("play-pause");
    });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 450)));
    expect(lyrics).toHaveBeenCalledTimes(1);

    // Leave the shared browser demo in its usual playing state for other tests.
    if ((await bridge.getNowPlaying()).status === "paused") {
      await bridge.mediaControl("play-pause");
    }
    unmount();
  });
});
