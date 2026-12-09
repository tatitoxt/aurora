import { expect, test } from "@playwright/test";

test.describe("Noctbeat landing", () => {
  test("explains the free player and premium immersive tier", async ({ page }) => {
    await page.goto("/");
    await expect(page.locator("h1")).toContainText("Your music.");
    await expect(page.locator("#experience")).toContainText("FREE, ALWAYS");
    await expect(page.locator("#experience")).toContainText("THE IMMERSIVE SIDE");
    await expect(page.locator("#experience")).toContainText("Lyrics in the Browse player");
    await expect(page.locator("#pricing")).toContainText("One-time license, no subscription");
    await expect(page.locator(".site-header")).toContainText("Noctbeat");
  });

  test("plays the real product demo in the hero and respects reduced motion", async ({ page }) => {
    await page.goto("/");
    const video = page.locator(".stage-frame video");
    await expect(video).toBeVisible();
    await expect(video).toHaveAttribute("muted", "");
    await expect(video).toHaveAttribute("loop", "");
    await expect.poll(() => video.evaluate((el) => (el as HTMLVideoElement).readyState)).toBeGreaterThanOrEqual(2);
    await page.waitForTimeout(500);
    expect(await video.evaluate((el) => (el as HTMLVideoElement).currentTime)).toBeGreaterThan(0);
  });

  test("pauses the hero product demo when reduced motion is preferred", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/");
    const video = page.locator(".stage-frame video");
    await expect(video).toBeVisible();
    await expect.poll(() => video.evaluate((el) => (el as HTMLVideoElement).paused)).toBe(true);
  });

  test("shows honest checkout status and links to the release page", async ({ page }) => {
    await page.goto("/");
    await expect(page.locator("#buy-link")).toHaveAttribute("aria-disabled", "true");
    await expect(page.locator("#buy-link")).toHaveAttribute("tabindex", "-1");
    await expect(page.locator("#buy-link")).not.toHaveAttribute("href", /./);
    await expect(page.locator("#buy-link")).not.toBeFocused();
    expect(new URL(page.url()).hash).toBe("");
    await page.locator("#buy-link").click();
    expect(new URL(page.url()).hash).toBe("");
    await expect(page.locator("#hero-download")).toHaveAttribute("href", "https://github.com/tatitoxt/aurora/releases");
    await expect(page.locator("#nav-download")).toHaveAttribute("href", "https://github.com/tatitoxt/aurora/releases");
    await expect(page.locator("#closing-download")).toHaveAttribute("href", "https://github.com/tatitoxt/aurora/releases");
    await expect(page.locator("#pricing")).toContainText("checkout will appear here when sales open");
    await expect(page.locator("#download")).toContainText("first release is ready");
    await page.locator("#lang-toggle").click();
    await expect(page.locator("#download")).toContainText("primer release");
  });

  test("does not enable checkout for an unrelated or malformed URL", async ({ page }) => {
    await page.addInitScript(() => {
      const branding = (window as unknown as { BRANDING: { checkoutUrl: string; licenseProductId: number } }).BRANDING;
      branding.checkoutUrl = "https://evil.example/checkout/buy/real-looking-id";
      branding.licenseProductId = 12345;
    });
    await page.goto("/");
    await expect(page.locator("#buy-link")).toHaveAttribute("aria-disabled", "true");
    await expect(page.locator("#buy-link")).not.toHaveAttribute("href", /./);
  });

  test("skip link moves focus to the main content and updates the hash", async ({ page }) => {
    await page.goto("/");
    await page.keyboard.press("Tab");
    await expect(page.locator(".skip-link")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.locator("#main")).toBeFocused();
    expect(new URL(page.url()).hash).toBe("#main");
  });

  test("toggles ES/EN copy", async ({ page }) => {
    await page.goto("/");
    await page.locator("#lang-toggle").click();
    await expect(page.locator("h1")).toContainText("Tu música.");
    await expect(page.locator("html")).toHaveAttribute("lang", "es");
    await page.locator("#lang-toggle").click();
    await expect(page.locator("h1")).toContainText("Your music.");
  });

  test("remembers language across reload", async ({ page }) => {
    await page.goto("/");
    await page.locator("#lang-toggle").click();
    await page.reload();
    await expect(page.locator("h1")).toContainText("Tu música.");
  });

  test("migrates the previous saved language preference", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("lang", "es"));
    await page.goto("/");
    await expect(page.locator("h1")).toContainText("Tu música.");
    await expect.poll(() => page.evaluate(() => localStorage.getItem("noctbeat.language"))).toBe("es");
  });

  test("mobile navigation opens and closes on section selection", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/");
    await page.locator("#menu-toggle").click();
    await expect(page.locator("#menu-toggle")).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator("#mobile-nav")).toBeVisible();
    await page.locator("#mobile-nav a[href='#pricing']").click();
    await expect(page.locator("#menu-toggle")).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator("#mobile-nav")).toBeHidden();
  });



  test("legal and support pages disclose third-party content and setup limits", async ({ page }) => {
    await page.goto("/terms.html");
    await expect(page.locator("main")).toContainText("does not own, host or license the songs");
    await expect(page.locator("main")).toContainText("not affiliated with or endorsed by Spotify, YouTube");
    await page.goto("/privacy.html");
    await expect(page.locator("main")).toContainText("sends it only to the Noctbeat app running on your computer");
    await page.goto("/refunds.html");
    await expect(page.locator("main")).toContainText("14 days");
    await page.goto("/support.html");
    await expect(page.locator("main")).toContainText("Chrome, Brave or Edge");
    await expect(page.locator("main")).toContainText("unknown publisher");
    await expect(page.locator("main")).toContainText("Amazon Music is currently partial/experimental");
    await expect(page.locator('a[href*="docs/PROVIDERS.md"]')).toBeVisible();
    await expect(page.locator('a[href$="Noctbeat-Bridge-Chromium.zip"]')).toBeVisible();
    await expect(page.locator('a[href$="Noctbeat-Bridge-Firefox.zip"]')).toBeVisible();
  });

  test("answers product and availability questions", async ({ page }) => {
    await page.goto("/");
    await expect(page.locator(".faq-list")).toContainText("Noctbeat doesn’t host a music catalog");
    await expect(page.locator(".faq-list")).toContainText("The one-time license and public installers are not live yet");
  });
});
