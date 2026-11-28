import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { bridge } from "../bridge";
import PremiumLock from "../PremiumLock";

describe("PremiumLock checkout", () => {
  it("explains that sales are closed and cannot open the placeholder checkout", () => {
    const openUrl = vi.spyOn(bridge, "openUrl");
    render(
      <MemoryRouter>
        <PremiumLock />
      </MemoryRouter>,
    );

    const button = screen.getByRole("button", { name: "Sales not open yet" });
    expect(button).toBeDisabled();
    fireEvent.click(button);
    expect(openUrl).not.toHaveBeenCalled();
    openUrl.mockRestore();
  });
});
