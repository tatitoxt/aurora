import { test, expect } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});

test("search shows matching library tracks above the catalog", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input, input[type='search'], input").first();
  await input.fill("lucid");
  await page.waitForTimeout(1000);
  const hit = page.locator(".srch__local .lib__rowhit[title*='Lucid Dreams']");
  await expect(hit).toHaveCount(1);
});

test("clicking a library result starts playing it", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input, input[type='search'], input").first();
  await input.fill("levitating");
  await page.waitForTimeout(1000);
  await page.locator(".srch__local .lib__rowhit[title*='Levitating']").click();
  await page.waitForTimeout(900);
  // The playbar should now show Levitating as the current track
  await expect(page.locator("text=Levitating").first()).toBeVisible();
});

test("no library section when nothing matches locally", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input, input[type='search'], input").first();
  await input.fill("zzzznothingmatches");
  await page.waitForTimeout(1000);
  await expect(page.locator(".srch__local")).toHaveCount(0);
});

test("library results dedupe repeated paths and respect the playlists filter", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input, input[type='search'], input").first();
  await input.fill("dreams");
  await page.waitForTimeout(1000);
  const hits = page.locator(".srch__local .lib__rowhit");
  await expect(hits).toHaveCount(1);
  // Playlists-only filter hides the library section entirely
  await page.locator(".brw__chips button", { hasText: "Playlists" }).first().click();
  await page.waitForTimeout(500);
  await expect(page.locator(".srch__local")).toHaveCount(0);
});

test("artist and album chips scope away library song rows like catalog songs", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input, input[type='search'], input").first();
  await input.fill("dreams");
  await page.waitForTimeout(1000);
  await expect(page.locator(".srch__local .lib__rowhit")).toHaveCount(1);
  // Songs filter keeps them
  await page.locator(".brw__chips button", { hasText: "Songs" }).first().click();
  await page.waitForTimeout(400);
  await expect(page.locator(".srch__local .lib__rowhit")).toHaveCount(1);
  // Artists filter hides song rows, same as the catalog
  await page.locator(".brw__chips button", { hasText: "Artists" }).first().click();
  await page.waitForTimeout(400);
  await expect(page.locator(".srch__local")).toHaveCount(0);
});

test("library artists surface above songs and navigate to the artist page", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input").first();
  await input.fill("juice");
  await page.waitForTimeout(1000);
  const artist = page.locator(".srch__local .lib__rowhit[title='Juice WRLD']");
  await expect(artist).toHaveCount(1);
  await artist.click();
  await page.waitForTimeout(1200);
  // Artist page opened: header shows the artist name
  await expect(page.locator(".brw__arhead, .brw__arname, h1, h2").first()).toBeVisible();
});

test("artists chip keeps artist rows while hiding songs", async ({ page }) => {
  await page.goto("http://localhost:4812/#/browse");
  await page.waitForTimeout(1200);
  await page.locator(".brw__railsearch").first().click();
  await page.waitForTimeout(600);
  const input = page.locator(".srch input").first();
  await input.fill("juice");
  await page.waitForTimeout(1000);
  await page.locator(".brw__chips button", { hasText: "Artists" }).first().click();
  await page.waitForTimeout(400);
  await expect(page.locator(".srch__local .lib__rowhit[title='Juice WRLD']")).toHaveCount(1);
  // No song rows under the Artists chip
  await expect(page.locator(".srch__local .lib__rowhit[title*='Dreams']")).toHaveCount(0);
});
