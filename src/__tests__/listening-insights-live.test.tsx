import { act, cleanup, render, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bridge } from "../bridge";
import StatsPage from "../pages/Stats";
import WrappedPage from "../pages/Wrapped";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function invalidateDemoHistory() {
  await act(async () => {
    await bridge.queueMove(0, 1);
  });
}

describe("listening insights", () => {
  it("refresh Stats when a finished play is recorded", async () => {
    const spy = vi.spyOn(bridge, "getStats");
    render(
      <MemoryRouter>
        <StatsPage />
      </MemoryRouter>,
    );
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    await invalidateDemoHistory();
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(2));
  });

  it("refresh Recap when a finished play is recorded", async () => {
    const spy = vi.spyOn(bridge, "getWrapped");
    render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    await invalidateDemoHistory();
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(2));
  });
});
