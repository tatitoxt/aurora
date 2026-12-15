import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { StickerPicker } from "../Stickers";

describe("StickerPicker", () => {
  it("labels glyph buttons with localized accessible names", () => {
    render(<StickerPicker onDone={() => {}} />);
    expect(screen.getByRole("button", { name: "Add Star sticker" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add Guitar sticker" })).toBeTruthy();
  });
});
