import { expect, test } from "@playwright/test";

const APP = "http://localhost:4812";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});

test("hiding a queue track lists it in settings with its folder, and unhide restores the empty state", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Queue" }).first().click();
  const row = page.locator(".lib__rowhit").first();
  await expect(row).toBeVisible();
  await row.click({ button: "right" });
  const menu = page.locator(".brw__ctx");
  await expect(menu).toBeVisible();
  await menu.getByRole("button", { name: "Hide this song" }).click();
  await expect(menu).toHaveCount(0);

  await page.goto(`${APP}/#/settings`);
  const group = page.locator('[data-setgrp="interface"], .settings').first();
  await expect(group).toContainText("Hidden songs");
  const list = page.locator('[data-setgrp] .stolist', { hasText: "Lucid Dreams" }).first();
  // The hidden row shows the track title, its folder meta and an Unhide pill.
  const hiddenRow = page.locator(".stolist__row", { hasText: "Lucid Dreams" }).first();
  await hiddenRow.scrollIntoViewIfNeeded();
  await expect(hiddenRow).toBeVisible();
  await expect(hiddenRow.locator(".stolist__label")).toContainText("Lucid Dreams");
  await expect(hiddenRow.locator(".stolist__meta")).toContainText("/demo");
  await hiddenRow.getByRole("button", { name: "Unhide" }).click();
  await expect(page.locator(".stolist--empty")).toBeVisible();
  await expect(page.locator(".stolist--empty")).toContainText("Nothing hidden yet");

  // Reloading keeps the empty state (nothing persisted).
  await page.reload();
  await expect(page.locator(".stolist--empty")).toBeVisible();
});

test("storage rows render icon chips, sizes and quiet clear pills", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  const rows = page.locator(".stolist__row", { hasText: "Listening history" });
  await rows.first().scrollIntoViewIfNeeded();
  await expect(rows.first().locator(".stolist__icon")).toBeVisible();
  await expect(rows.first().locator(".stolist__meta")).toContainText(/B|KB|MB/);
  await expect(rows.first().getByRole("button", { name: "Clear" })).toBeVisible();
  // Hover brightens the row without layout shift.
  const boxBefore = await rows.first().boundingBox();
  await rows.first().hover();
  const boxAfter = await rows.first().boundingBox();
  expect(boxBefore?.height).toBe(boxAfter?.height);
});
