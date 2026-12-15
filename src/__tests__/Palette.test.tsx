import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Palette, { fuzzy, openPalette } from "../Palette";
import { bridge } from "../bridge";

afterEach(cleanup);

describe("Palette lazy activation", () => {
  it("can mount already open for the first lazy activation", () => {
    render(
      <MemoryRouter>
        <Palette initialOpen />
      </MemoryRouter>,
    );
    expect(screen.getByPlaceholderText("Type a command or search tracks…")).toBeInTheDocument();
  });
});

describe("Palette settings commands", () => {
  it("arms the end-of-track sleep timer through its dedicated command", async () => {
    await bridge.setSleepEndOfTrack(false);
    render(
      <MemoryRouter>
        <Palette initialOpen />
      </MemoryRouter>,
    );

    fireEvent.click(await screen.findByText("Sleep timer end of track"));
    await expect.poll(() => bridge.getSettings().then((s) => s.sleepEndOfTrack)).toBe(true);
    await bridge.setSleepEndOfTrack(false);
  });

  it("toggles private session from the current settings, not palette load state", async () => {
    await bridge.patchSettings({ privateSession: true });
    render(
      <MemoryRouter>
        <Palette initialOpen />
      </MemoryRouter>,
    );

    fireEvent.click(await screen.findByText("Toggle private session"));
    await expect.poll(() => bridge.getSettings().then((s) => s.privateSession)).toBe(false);
    await bridge.patchSettings({ privateSession: false });
  });
});

describe("Palette keyboard input", () => {
  it("does not run commands while an IME composition is active", async () => {
    render(
      <MemoryRouter>
        <Palette />
      </MemoryRouter>,
    );
    act(() => openPalette());
    const input = await screen.findByPlaceholderText("Type a command or search tracks…");

    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    expect(screen.getByPlaceholderText("Type a command or search tracks…")).toBeInTheDocument();

    fireEvent.keyDown(input, { key: "Enter", isComposing: false });
    expect(screen.queryByPlaceholderText("Type a command or search tracks…")).not.toBeInTheDocument();
  });
});

describe("palette fuzzy search", () => {
  it("matches localized commands without requiring accents", () => {
    expect(fuzzy("bibliotheque", "Ouvrir la bibliothèque")).toBeGreaterThanOrEqual(0);
    expect(fuzzy("configuracoes", "Abrir configurações")).toBeGreaterThanOrEqual(0);
    expect(fuzzy("cancion", "canción")).toBeGreaterThanOrEqual(0);
  });

  it("prefers exact accented words over unrelated accent-folded matches", () => {
    const desktopLyrics = fuzzy("área", "Alternar letras na área de trabalho");
    const stats = fuzzy("área", "Abrir estatísticas de audição");
    expect(desktopLyrics).toBeGreaterThanOrEqual(0);
    expect(desktopLyrics).toBeGreaterThan(stats);
  });

  it("does not decompose Korean syllables into false matches", () => {
    const exact = fuzzy("사랑해", "사랑해");
    const longer = fuzzy("사랑해", "사랑했나봐");
    expect(exact).toBeGreaterThanOrEqual(0);
    expect(longer).toBe(-1);
  });

  it("still rejects unrelated text", () => {
    expect(fuzzy("settings", "bibliothèque")).toBe(-1);
  });
});
