import { describe, expect, it } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Settings from "../pages/Settings";
import { bridge } from "../bridge";

describe("sleep timer settings", () => {
  it("arms end-of-track through the dedicated command and shows it selected", async () => {
    await bridge.setSleepTimer(null);
    render(
      <MemoryRouter>
        <Settings />
      </MemoryRouter>,
    );
    // find the sleep timer select by its end-of-track option
    const eotOption = (await screen.findByText("End of track")) as HTMLOptionElement;
    const sel = eotOption.closest("select")!;
    fireEvent.change(sel, { target: { value: "eot" } });
    await expect.poll(() => bridge.getSettings().then((s) => s.sleepEndOfTrack)).toBe(true);
    expect((sel as HTMLSelectElement).value).toBe("eot");
    await bridge.setSleepEndOfTrack(false);
  });

  it("arming minutes clears end-of-track and vice versa", async () => {
    await bridge.setSleepEndOfTrack(true);
    await bridge.setSleepTimer(30);
    let s = await bridge.getSettings();
    expect(s.sleepEndOfTrack).toBe(false);
    expect(s.sleepTimerEndsMs).not.toBeNull();
    await bridge.setSleepEndOfTrack(true);
    s = await bridge.getSettings();
    expect(s.sleepEndOfTrack).toBe(true);
    expect(s.sleepTimerEndsMs).toBeNull();
    await bridge.setSleepEndOfTrack(false);
  });
});
