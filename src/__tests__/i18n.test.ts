import { describe, expect, it } from "vitest";
import { LOCALES, t } from "../i18n";
import en from "../i18n/en";

describe("locale dictionaries", () => {
  it("keeps every locale in key parity with English", () => {
    const expected = new Set(Object.keys(en));
    for (const [lang, dict] of Object.entries(LOCALES)) {
      expect(new Set(Object.keys(dict)), lang).toEqual(expected);
    }
  });

  it("localizes command-palette chrome in every locale", () => {
    for (const [lang, dict] of Object.entries(LOCALES)) {
      expect(dict["pal.placeholder"], lang).toBeTruthy();
      expect(dict["pal.playPause"], lang).toBeTruthy();
      expect(dict["pal.empty"], lang).toBeTruthy();
    }
  });

  it("inserts interpolation values literally", () => {
    expect(t("en", "pal.playTrack", { title: "Dance (A$$)" })).toBe(
      "Play “Dance (A$$)”",
    );
  });

  it("resolves regional and legacy locale tags to base translations", () => {
    expect(t("es_ES", "pal.playPause")).toBe("Reproducir / Pausar");
    expect(t("es-ES", "pal.playPause")).toBe("Reproducir / Pausar");
    expect(t("pt-BR", "pal.playPause")).toBe("Reproduzir / Pausar");
    expect(t("!!", "pal.playPause")).toBe("Play / Pause");
  });
});
