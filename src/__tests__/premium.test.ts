import { describe, expect, it } from "vitest";
import { licenseIsPremium, premiumEnforced, premiumEnforcedFor } from "../premium";
import { premiumCheckoutUrl } from "../PremiumLock";

describe("premium tier", () => {
  it("accepts valid and offline-grace licenses", () => {
    expect(licenseIsPremium({ state: "valid", customer_email: null, last_validated_ms: 1 })).toBe(true);
    expect(licenseIsPremium({ state: "offline", grace_until_ms: Date.now() + 60_000 })).toBe(true);
  });

  it("rejects unlicensed, invalid and unknown states", () => {
    expect(licenseIsPremium({ state: "unlicensed" })).toBe(false);
    expect(licenseIsPremium({ state: "invalid", reason: "x" })).toBe(false);
    expect(licenseIsPremium(null)).toBe(false);
    expect(licenseIsPremium({ state: "offline", grace_until_ms: Date.now() - 1 })).toBe(false);
  });

  it("fails closed in the packaged app when no Lemon Squeezy product is configured", () => {
    expect(premiumEnforcedFor(true, 0)).toBe(true);
    expect(premiumEnforcedFor(true, 123)).toBe(true);
    expect(premiumEnforcedFor(false, 0)).toBe(false);
    expect(premiumEnforced()).toBe(false); // Vitest uses the browser preview bridge.
  });

  it("does not expose a placeholder or third-party checkout as a purchase link", () => {
    expect(
      premiumCheckoutUrl({
        checkoutUrl: "https://noctbeat.lemonsqueezy.com/checkout/buy/REPLACE_WITH_PRODUCT_ID",
        licenseProductId: 0,
      }),
    ).toBeNull();
    expect(
      premiumCheckoutUrl({
        checkoutUrl: "https://evil.example/checkout/buy/real-id",
        licenseProductId: 123,
      }),
    ).toBeNull();
    expect(
      premiumCheckoutUrl({
        checkoutUrl: "https://noctbeat.lemonsqueezy.com/checkout/buy/variant_123",
        licenseProductId: 123,
      }),
    ).toBe("https://noctbeat.lemonsqueezy.com/checkout/buy/variant_123");
  });
});
