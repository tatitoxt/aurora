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

  it("retries a transient registration failure while still mounted", async () => {
    vi.useFakeTimers();
    const unregister = vi.fn();
    const start = vi
      .fn<() => Promise<() => void>>()
      .mockRejectedValueOnce(new Error("IPC not ready"))
      .mockResolvedValue(unregister);
    const cleanup = asyncSubscription(start);

    await vi.advanceTimersByTimeAsync(0);
    expect(start).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(100);
    expect(start).toHaveBeenCalledTimes(2);
    cleanup();
    vi.useRealTimers();
  });

  it("does not retry registration after cleanup", async () => {
    vi.useFakeTimers();
    const start = vi.fn<() => Promise<() => void>>().mockRejectedValue(new Error("IPC not ready"));
    const cleanup = asyncSubscription(start);

    await vi.advanceTimersByTimeAsync(0);
    cleanup();
    await vi.advanceTimersByTimeAsync(500);
    expect(start).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });
});
