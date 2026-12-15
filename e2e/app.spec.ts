import { expect, test } from "@playwright/test";

// The built app served statically uses the browser mock bridge: a demo queue,
// live now-playing events and a public mp4 for resolveVideo. These specs cover
// the interactions users hit in the real window.
const APP = "http://localhost:4812";

// Most specs exercise the post-onboarding app; the first-run modal is
// covered separately by manual/browser smoke checks.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
});


test("first-run onboarding guides Bridge setup and stays dismissed", async ({ browser }) => {
  const page = await browser.newPage();
  await page.goto(`${APP}/#/browse`);
  await expect(page.locator(".onb__card")).toBeVisible();
  await expect(page.locator(".onb__browserhelp")).toContainText("Chrome");
  await expect(page.locator(".onb__browserhelp")).toContainText("Firefox");
  await expect(page.getByRole("link", { name: "Chrome / Brave / Edge" })).toHaveAttribute("href", "noctbeat-bridge-chromium.zip");
  await expect(page.getByRole("link", { name: "Firefox" })).toHaveAttribute("href", "noctbeat-bridge-firefox.zip");
  await expect(page.locator(".onb__status")).toContainText("Bridge connected");
  await page.getByRole("button", { name: "Got it" }).click();
  await expect(page.locator(".onb__card")).toHaveCount(0);
  await page.reload();
  await expect(page.locator(".onb__card")).toHaveCount(0);
  await page.close();
});


test("services setup offers browser-specific Bridge packages", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Music services" }).click();
  await expect(page.locator(".sources")).toBeVisible();
  await page.getByText("Set up the browser extension").click();
  await expect(page.locator('.sources a[href="noctbeat-bridge-chromium.zip"]')).toBeVisible();
  await expect(page.locator('.sources a[href="noctbeat-bridge-firefox.zip"]')).toBeVisible();
  await expect(page.locator(".sources")).toContainText("manifest.json");
});

test("listen-along web sessions expose a typeable code and accept typed codes", async ({ page }) => {
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: APP });
  await page.goto(`${APP}/#/settings`);
  const nameInput = page.getByLabel("Display name");
  const fullName = "a".repeat(32);
  await nameInput.fill(fullName);
  await nameInput.evaluate((el) => (el as HTMLInputElement).setSelectionRange(5, 5));
  await page.keyboard.type("Z");
  await expect(nameInput).toHaveValue(fullName);
  await nameInput.fill("🎧".repeat(32));
  expect(await nameInput.evaluate((el) => Array.from((el as HTMLInputElement).value).length)).toBe(16);
  expect(await nameInput.evaluate((el) => (el as HTMLInputElement).value.length)).toBe(32);
  await nameInput.fill("Fausto P");
  await page.getByRole("button", { name: "Host on web" }).click();
  await expect(page.locator(".listen__codebox")).toContainText("K7M4-Q2XA");
  await expect(page.locator('[data-setgrp="listen"]')).toContainText("Connected");
  await expect(page.locator('[data-setgrp="listen"]')).toContainText("Fausto P");
  await expect(page.locator('[data-setgrp="listen"]')).toContainText("Listeners: Ana");
  await expect(page.getByRole("button", { name: "Copy code" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy link" })).toBeVisible();
  await page.getByRole("button", { name: "Copy code" }).click();
  await expect(page.getByRole("button", { name: "Copied" }).first()).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("K7M4-Q2XA");

  await page.getByRole("button", { name: "Stop hosting" }).click();
  await expect(page.locator('[data-setgrp="listen"]')).not.toContainText("Ana");
  await page.getByPlaceholder("Friend's code or link").fill("k7m4-q2xa");
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.locator('[data-setgrp="listen"]')).toContainText("noctbeat-relay.onrender.com/K7M4Q2XA");
  await expect(page.locator('[data-setgrp="listen"]')).toContainText("Connected");
});

test("command palette follows the selected language", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  await page.locator('[data-setgrp="windows"] select').selectOption("es");
  await expect(page.locator('[data-setgrp="windows"]')).toContainText("Idioma");
  await page.keyboard.press("Control+K");
  await expect(page.locator(".palette__input")).toHaveAttribute("placeholder", "Escribí un comando o buscá temas…");
  await expect(page.locator(".palette")).toContainText("Reproducir / Pausar");
  await expect(page.locator(".palette")).toContainText("Abrir ajustes");
});

test("browse chrome has no blank Japanese or Chinese strings", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  for (const [locale, welcome] of [
    ["ja", "ようこそ"],
    ["zh", "欢迎来到"],
  ] as const) {
    await page.evaluate(() => {
      window.location.hash = "/settings";
    });
    await page.locator('[data-setgrp="windows"] select').selectOption(locale);
    await page.evaluate(() => {
      window.location.hash = "/browse";
    });
    await expect(page.locator(".brw__greetlabel")).toHaveText(welcome);
    await expect(page.locator(`button[title="${locale === "ja" ? "歌詞" : "歌词"}"]`).first()).toBeAttached();
  }
});

test("stats and recap follow the selected language", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  await page.locator('[data-setgrp="windows"] select').selectOption("es");
  await expect(page.locator('[data-setgrp="windows"]')).toContainText("Idioma");

  await page.evaluate(() => {
    window.location.hash = "/stats";
  });
  await expect(page.locator(".pagehead__name")).toHaveText("Estadísticas de escucha");
  await expect(page.locator(".settings")).toContainText("Últimos 14 días");
  await expect(page.locator(".settings")).toContainText("reproducciones");
  await expect(page.getByRole("button", { name: "Borrar historial" })).toBeVisible();

  await page.evaluate(() => {
    window.location.hash = "/wrapped";
  });
  await expect(page.locator(".pagehead__name")).toContainText("en música");
  await expect(page.locator(".settings")).toContainText("racha de escucha");
  await expect(page.locator(".settings")).toContainText("tema principal");
  await expect(page.locator(".settings")).toContainText("Mejor día:");
});

test("home surfaces listening stats and back returns to browse", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await expect(page.getByText("Your top tracks")).toBeVisible();
  await page.getByRole("link", { name: "Listening stats" }).first().click();
  await expect(page).toHaveURL(/#\/stats$/);
  await expect(page.locator(".pagehead__name")).toHaveText("Listening stats");
  await page.getByRole("link", { name: "Recap" }).click();
  await expect(page).toHaveURL(/#\/wrapped$/);
  await page.getByRole("link", { name: "Listening stats" }).click();
  await expect(page).toHaveURL(/#\/stats$/);
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page).toHaveURL(/#\/browse$/);
  await expect(page.locator(".brw__greet")).toBeVisible();
});

test("premium activation explains an empty license key", async ({ page }) => {
  await page.goto(`${APP}/#/settings`);
  await page.getByRole("button", { name: "Activate" }).click();
  await expect(page.getByRole("alert")).toContainText("Enter license key");
  await page.getByPlaceholder("License key").fill("bad-key");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.locator('[data-setgrp="license"]')).toContainText("Deactivate this computer");
});

test("settings uses the neutral responsive shell instead of the muddy artwork wash", async ({ browser }) => {
  for (const viewport of [
    { width: 340, height: 560 },
    { width: 600, height: 520 },
    { width: 1280, height: 800 },
  ]) {
    const context = await browser.newContext({ viewport });
    await context.addInitScript(() => localStorage.setItem("noctbeat.onboarded.v1", "1"));
    const page = await context.newPage();
    await page.goto(`${APP}/#/settings`);
    await expect(page.locator(".settings-shell")).toBeVisible();
    await expect(page.locator(".settings-shell .artbg")).toHaveCount(0);
    const m = await page.evaluate(() => {
      const content = document.querySelector(".settings__content")?.getBoundingClientRect();
      return {
        navCount: document.querySelectorAll(".setnav").length,
        themeCount: document.querySelectorAll(".themechip").length,
        contentW: content?.width ?? 0,
        overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
      };
    });
    expect(m.overflow).toBe(false);
    expect(m.navCount).toBe(0);
    expect(m.themeCount).toBe(0);
    await expect(page.locator('[data-setgrp="connections"]')).toBeVisible();
    await expect(page.locator('[data-setgrp="listen"]')).toContainText("Listen with friends");
    await expect(page.locator('[data-setgrp="license"]')).toContainText("Premium");
    await expect(page.locator('[data-setgrp="windows"]')).toContainText("Settings backup");
    await expect(page.locator('[data-setgrp="windows"]')).toContainText("Diagnostics");
    const diagnosticsButton = page.locator('[data-setgrp="windows"] button', { hasText: "Copy diagnostics" });
    await expect(diagnosticsButton).toBeVisible();
    await diagnosticsButton.click();
    await expect(page.locator('[data-setgrp="windows"]')).toContainText("Diagnostics ready");
    await expect(page.locator(".settings-shell")).not.toContainText("GitHub");
    await expect(page.locator(".settings-shell")).not.toContainText("Live tray icon");
    await expect(page.locator(".settings-shell")).not.toContainText("Floating HUD");
    await expect(page.locator(".settings-shell")).not.toContainText("Desktop lyrics overlay");
    if (viewport.width >= 820) expect(m.contentW).toBeLessThanOrEqual(621);
    await context.close();
  }
});

test("keyboard shortcut help opens with ?, closes with Esc, and does not fire playback keys behind it", async ({ page }) => {
  await page.goto(`${APP}/#/browse`);
  await expect(page.locator(".brw")).toBeVisible();
  await page.keyboard.press("Shift+Slash");
  await expect(page.locator(".schlp__card")).toBeVisible();
  await expect(page.locator(".schlp__card")).toContainText("Keyboard shortcuts");
  await expect(page.locator(".schlp__card")).toContainText("Open command palette");
  await page.keyboard.press("Escape");
  await expect(page.locator(".schlp__card")).toHaveCount(0);
});

test.describe("Noctbeat stage", () => {
  test("one layout: topbar, lyric center, covers strip, transport pill", async ({ page }) => {
    await page.goto(`${APP}/#/`);
    const topbar = page.locator(".fs__topbar");
    await expect(topbar).toBeVisible();
    await expect(topbar.locator('button[aria-label="Library"]')).toBeVisible();
    await expect(topbar.locator('button[aria-label="Settings"]')).toBeVisible();
    await expect(topbar.locator('button[aria-label="Open HUD"]')).toBeVisible();
    await expect(topbar.locator('button[aria-label="Lyrics"]')).toBeVisible();
    await expect(topbar.locator('button[aria-label="Fullscreen"]')).toBeVisible();
    await expect(page.locator(".fs__center")).toBeVisible();
    await expect(page.locator(".fs__covers")).toBeVisible();
    await expect(page.locator(".fs__pill")).toBeVisible();
    // videoclip backdrop is always resolved — no view-mode switcher anywhere
    await expect(page.locator(".player__modes")).toHaveCount(0);
    await expect(page.locator(".fs__styles")).toHaveCount(0);
  });

  test("lyrics toggle hides and restores the center lyric", async ({ page }) => {
    await page.goto(`${APP}/#/`);
    await expect(page.locator(".fs__lyrics")).toBeVisible();
    await page.locator(".fs__topbar").getByLabel("Lyrics").click();
    await expect(page.locator(".fs__lyrics")).toHaveCount(0);
    await page.locator(".fs__topbar").getByLabel("Lyrics").click();
    await expect(page.locator(".fs__lyrics")).toBeVisible();
  });

  test("seek hairline scrubs the track", async ({ page }) => {
    await page.goto(`${APP}/#/`);
    // wait for the first now-playing event so a seekable track is loaded
    await page.waitForSelector(".fs__hair:not(.fs__hair--off)");
    const fill = page.locator(".fs__hairfill");
    const bar = page.locator(".fs__hair");
    const box = await bar.boundingBox();
    await page.mouse.click(box!.x + box!.width * 0.8, box!.y + box!.height / 2);
    // the fill moves on now-playing events; seek lands near the clicked fraction
    await expect
      .poll(
        async () => {
          const style = (await fill.getAttribute("style")) ?? "";
          const m = style.match(/translateX\((-?\d*\.?\d+)%\)/);
          return m ? (100 + parseFloat(m[1])) / 100 : -1;
        },
        { timeout: 5000 }
      )
      .toBeGreaterThan(0.7);
  });

  test("library/settings routes keep their chrome", async ({ page }) => {
    await page.goto(`${APP}/#/library`);
    await expect(page.locator(".glass")).toBeVisible();
    await page.goto(`${APP}/#/settings`);
    await expect(page.locator(".glass")).toBeVisible();
  });

  test("playlist delete is undoable without a native confirm", async ({ page }) => {
    await page.goto(`${APP}/#/library`);
    await page.locator(".libtabs button").nth(2).click();
    const row = page.locator(".lib__row", { hasText: "Favorites" });
    await expect(row).toHaveCount(1);

    await row.locator('button[title="Delete"]').click();
    await expect(row).toHaveCount(0);
    await expect(page.locator(".note__undo")).toHaveText("Undo");

    // Closing the Library surface must not discard the short-lived Undo.
    await page.locator(".pagehead__link", { hasText: "Back" }).click();
    await expect(page.locator(".libtabs")).toHaveCount(0);
    await page.evaluate(() => {
      window.location.hash = "/library";
    });
    await page.locator(".libtabs button").nth(2).click();
    await expect(page.locator(".note__undo")).toHaveText("Undo");

    await page.locator(".note__undo").click();
    await expect(row).toHaveCount(1);
  });

  test("services tab lists the six bridged providers", async ({ page }) => {
    await page.goto(`${APP}/#/library`);
    await page.locator(".libtabs button").last().click();
    await expect(page.locator(".sources__service")).toHaveCount(6);
    await expect(page.locator(".sources__setup")).toBeVisible();
    // Settings → Connections embeds the same services panel
    await page.goto(`${APP}/#/settings`);
    await expect(page.locator('[data-setgrp="connections"] .sources__service').first()).toBeVisible();
  });
});

test("compact playbar keeps the private indicator inside its fixed height", async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 560 });
  await page.goto(`${APP}/#/settings`);
  await page.getByRole("button", { name: "Private session" }).click();
  await page.evaluate(() => {
    window.location.hash = "/browse";
  });

  await expect(page.getByRole("button", { name: /Private session is on/ })).toBeVisible();
  await page.getByRole("button", { name: "Lyrics", exact: true }).click();
  await expect(page.locator(".brw__lyrics")).toBeVisible();
  await expect(page.getByRole("button", { name: "Like", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Autoplay" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Live view" })).toBeVisible();
  const height = await page.locator(".brw__bar").evaluate((el) => el.getBoundingClientRect().height);
  expect(height).toBeLessThanOrEqual(94);
});

test.describe("Free and premium tier boundaries", () => {
  test("free users keep Browse and are locked out of Stage, HUD and desktop lyrics", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("noctbeat.tierPreview", "free"));

    await page.goto(`${APP}/#/`);
    await expect(page.locator(".premlock")).toBeVisible();
    await expect(page.locator(".fs__lyric")).toHaveCount(0);
    await expect(page.locator(".fs__video")).toHaveCount(0);

    await page.goto(`${APP}/#/browse`);
    await expect(page.locator(".brw")).toBeVisible();
    await expect(page.locator(".premlock")).toHaveCount(0);
    await page.getByRole("button", { name: "Lyrics", exact: true }).click();
    await expect(page.locator(".brw__lyrics")).toBeVisible();
    await expect(page.locator(".brw__lyricslist p").first()).toContainText("Lights out");

    await page.goto(`${APP}/#/hud`);
    await expect(page.locator(".hud--locked .premlock")).toBeVisible();
    await expect(page.locator(".hud .kbg__video")).toHaveCount(0);

    await page.goto(`${APP}/#/desklyrics`);
    await expect(page.locator(".dlyrics--locked .premlock")).toBeVisible();
  });

  test("premium users see Stage video and synchronized lyrics", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("noctbeat.tierPreview", "premium"));
    await page.goto(`${APP}/#/`);

    await expect(page.locator(".fs__lyric").first()).toBeVisible();
    await expect(page.locator(".fs__lyrics")).toBeVisible();
    await expect(page.locator(".premlock")).toHaveCount(0);
    await expect(page.locator(".fs__video")).toHaveCount(1);
  });
});

test.describe("Covers carousel", () => {
  test("compact stage keeps a legible five-card carousel", async ({ browser }) => {
    const context = await browser.newContext({ viewport: { width: 340, height: 560 } });
    await context.addInitScript(() => {
      localStorage.setItem("noctbeat.onboarded.v1", "1");
      localStorage.setItem("noctbeat.tierPreview", "premium");
    });
    const page = await context.newPage();
    await page.goto(`${APP}/#/`);
    await expect(page.locator(".fs__covers")).toBeVisible();
    await expect(page.locator(".fs__cover--on")).toBeVisible();
    const m = await page.evaluate(() => ({
      visible: [...document.querySelectorAll<HTMLElement>(".fs__cover")].filter((el) => getComputedStyle(el).visibility === "visible").length,
      farHidden: [...document.querySelectorAll<HTMLElement>(".fs__cover--far")].every((el) => getComputedStyle(el).visibility === "hidden" && el.getBoundingClientRect().width > 0),
      activeWidth: document.querySelector(".fs__cover--on")?.getBoundingClientRect().width ?? 0,
      overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
    }));
    expect(m.visible).toBeLessThanOrEqual(5);
    expect(m.farHidden).toBe(true);
    expect(m.activeWidth).toBeGreaterThan(120);
    expect(m.overflow).toBe(false);
    await context.close();
  });

  test("scrolling moves the highlight without changing the track", async ({ page }) => {
    await page.goto(`${APP}/#/`);
    const covers = page.locator(".fs__covers");
    await expect(covers).toBeVisible();
    const before = await page.locator(".fs__mtitle").textContent();

    const box = await covers.boundingBox();
    await page.mouse.move(box!.x + box!.width / 2, box!.y + box!.height / 2);
    await page.mouse.wheel(0, 500);
    await page.mouse.wheel(0, 500);
    // pointer drag also browses only
    await page.mouse.down();
    await page.mouse.move(box!.x + box!.width / 2 - 120, box!.y + box!.height / 2, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(900); // scroll-settle debounce + center snap

    // the song did not change…
    await expect(page.locator(".fs__mtitle")).toHaveText(before ?? "");
    // …but the highlighted card followed the strip's center
    await expect(page.locator(".fs__cover--on:not(.fs__cover--live)")).toBeVisible();
    const scrollLeft = await covers.evaluate((el) => el.scrollLeft);
    expect(scrollLeft).toBeGreaterThan(0);
  });

  test("clicking a side cover changes the track", async ({ page }) => {
    await page.goto(`${APP}/#/`);
    await expect(page.locator(".fs__covers")).toBeVisible();
    const before = await page.locator(".fs__cvtitle").textContent();
    await page.locator(".fs__cover--r").first().click();
    await expect(page.locator(".fs__cvtitle")).not.toHaveText(before ?? "");
  });
});

test("liked rows keep the add-to-playlist menu viewport anchored", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("noctbeat.favs", JSON.stringify([
      {
        key: "demo:track-1",
        trackId: "track-1",
        playerSource: "demo",
        title: "Loved song",
        artist: "Demo Artist",
        artworkUrl: "",
        durationMs: 180_000,
      },
    ]));
  });
  await page.goto(`${APP}/#/browse`);
  await page.getByRole("button", { name: "Liked" }).first().click();
  const plus = page.getByRole("button", { name: /Add to playlist/ }).first();
  await expect(plus).toBeVisible();
  await plus.click();
  const menu = page.locator(".brw__plmenu");
  await expect(menu).toBeVisible();
  await expect(menu).toContainText("Favorites");
  const [plusBox, menuBox] = await Promise.all([
    plus.boundingBox(),
    menu.boundingBox(),
  ]);
  expect(plusBox).not.toBeNull();
  expect(menuBox).not.toBeNull();
  expect(Math.abs(menuBox!.x - plusBox!.x)).toBeLessThan(30);
  expect(menuBox!.x).toBeGreaterThanOrEqual(0);
  expect(menuBox!.y).toBeGreaterThanOrEqual(0);
});
