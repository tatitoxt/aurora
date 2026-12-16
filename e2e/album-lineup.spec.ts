import { test, expect } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});

const ALBUM_URL = "http://localhost:4812/#/album/The%20Weeknd/After%20Hours";

test("album page offers play-next and add-to-queue for the whole album", async ({ page }) => {
  await page.goto(ALBUM_URL);
  await page.waitForTimeout(1500);
  await expect(page.locator(".art__radio", { hasText: "Play next" })).toHaveCount(1);
  await expect(page.locator(".art__radio", { hasText: "Add to queue" })).toHaveCount(1);
});

test("play next lines the album up behind the playing track", async ({ page }) => {
  await page.goto(ALBUM_URL);
  await page.waitForTimeout(1500);
  await page.locator(".art__radio", { hasText: "Play next" }).click();
  await page.waitForTimeout(900);
  // Queue reflects the move: Blinding Lights lands right after the playing track
  await page.goto("http://localhost:4812/#/browse");
  await page.getByRole("button", { name: "Queue" }).first().click();
  await page.locator(".lib__rowhit").first().waitFor();
  const rows = page.locator(".lib__rowhit");
  const titles = await rows.evaluateAll((els) => els.map((e) => e.getAttribute("title") ?? ""));
  expect(titles.length).toBeGreaterThan(1);
  expect(titles[1]).toContain("Blinding Lights");
});

test("add to queue moves the album to the end", async ({ page }) => {
  await page.goto(ALBUM_URL);
  await page.waitForTimeout(1500);
  await page.locator(".art__radio", { hasText: "Add to queue" }).click();
  await page.waitForTimeout(900);
  await page.goto("http://localhost:4812/#/browse");
  await page.getByRole("button", { name: "Queue" }).first().click();
  await page.locator(".lib__rowhit").first().waitFor();
  const rows = page.locator(".lib__rowhit");
  const titles = await rows.evaluateAll((els) => els.map((e) => e.getAttribute("title") ?? ""));
  expect(titles[titles.length - 1]).toContain("Blinding Lights");
});
