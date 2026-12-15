import { renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useExtStatus } from "../useExtStatus";

describe("useExtStatus", () => {
  it("loads the initial extension snapshot without polling", async () => {
    const { result } = renderHook(() => useExtStatus());
    await waitFor(() => expect(result.current?.tabs).toBe(1));
    expect(result.current?.provider).toBe("open.spotify.com");
  });

  it("stays empty while inactive", () => {
    const { result } = renderHook(() => useExtStatus(false));
    expect(result.current).toBeNull();
  });
});
