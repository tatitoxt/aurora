import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Palette, { openPalette } from "../Palette";

afterEach(cleanup);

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
