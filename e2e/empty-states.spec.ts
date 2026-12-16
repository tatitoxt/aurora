import { expect, test } from "@playwright/test";

const APP = "http://localhost:4812";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});

test("empty liked view guides into search with one action", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Liked" }).first().click();
  const empty = page.locator(".empty");
  await expect(empty).toBeVisible();
  await expect(empty.locator(".empty__title")).toContainText("Songs you like will live here");
  await expect(empty.locator(".empty__hint")).toContainText("Tap the heart");
  await expect(empty.locator(".empty__icon")).toBeVisible();
  // No dead play affordance: the hero hides until there is something to play.
  await expect(page.locator(".lib__hero")).toHaveCount(0);
  await empty.getByRole("button", { name: "Find music" }).click();
  await expect(page.locator(".srch, [class*=srch]").first()).toBeVisible();
  await expect(page.getByText("Browse all")).toBeVisible();
});

test("empty states localize their title and action", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  await page.locator('[data-setgrp="windows"] select').selectOption("es");
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Favoritos" }).first().click();
  await expect(page.locator(".empty__title")).toContainText("van a vivir acá");
  await expect(page.locator(".empty__cta")).toContainText("Buscar música");
});
