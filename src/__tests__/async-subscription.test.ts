import { describe, expect, it, vi } from "vitest";
import { asyncSubscription } from "../bridge";

describe("asyncSubscription", () => {
  it("unregisters a listener that resolves after cleanup", async () => {
    const unregister = vi.fn();
    let resolveRegistration: ((u: () => void) => void) | undefined;
    const cleanup = asyncSubscription(
      () =>
        new Promise<() => void>((resolve) => {
          resolveRegistration = resolve;
        }),
    );

    cleanup();
    resolveRegistration?.(unregister);
    await Promise.resolve();
    expect(unregister).toHaveBeenCalledTimes(1);
  });

  it("unregisters immediately once registered and is idempotent", async () => {
    const unregister = vi.fn();
    const cleanup = asyncSubscription(() => Promise.resolve(unregister));
    await Promise.resolve();
    cleanup();
    cleanup();
    expect(unregister).toHaveBeenCalledTimes(1);
  });
});
