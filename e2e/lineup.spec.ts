import { expect, test } from "@playwright/test";

const APP = "http://localhost:4812";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});

test("play next and add to queue reorder the queue without duplicating", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Queue" }).first().click();
  const rows = page.locator(".lib__rowhit");
  await expect(rows.first()).toBeVisible();

  const titles = async () =>
    (await rows.evaluateAll((els) => els.map((e) => e.getAttribute("title") ?? ""))).filter(Boolean);

  // Play next moves the track right after the playing one (index 0 in demo).
  const levitating = page.locator(".lib__rowhit[title*='Levitating']").first();
  await levitating.scrollIntoViewIfNeeded();
  await levitating.click({ button: "right" });
  const menu = page.locator(".brw__ctx");
  await expect(menu).toBeVisible();
  await menu.getByRole("button", { name: "Play next" }).click();
  await expect(menu).toHaveCount(0);
  await expect
    .poll(async () => (await titles())[1] ?? "")
    .toContain("Levitating");
  // No duplicate further down.
  expect((await titles()).filter((t) => t.includes("Levitating"))).toHaveLength(1);

  // Add to queue moves it to the end instead of duplicating.
  const starboy = page.locator(".lib__rowhit[title*='Starboy']").first();
  await starboy.scrollIntoViewIfNeeded();
  await starboy.click({ button: "right" });
  await expect(menu).toBeVisible();
  await menu.getByRole("button", { name: "Add to queue" }).click();
  await expect(menu).toHaveCount(0);
  await expect
    .poll(async () => {
      const ts = await titles();
      return ts[ts.length - 1] ?? "";
    })
    .toContain("Starboy");
  expect((await titles()).filter((t) => t.includes("Starboy"))).toHaveLength(1);

  // The playing track is still first and untouched.
  expect((await titles())[0]).toContain("Lucid Dreams");
});
