import { beforeAll, describe, expect, it } from "vitest";
import { LANG_ORDER, loadLocale, t } from "../i18n";
import en from "../i18n/en";
import es from "../i18n/es";
import pt from "../i18n/pt";
import fr from "../i18n/fr";
import de from "../i18n/de";
import itLocale from "../i18n/it";
import ja from "../i18n/ja";
import zh from "../i18n/zh";
import ko from "../i18n/ko";

const LOCALES = { en, es, pt, fr, de, it: itLocale, ja, zh, ko };

beforeAll(async () => {
  await Promise.all(LANG_ORDER.map((lang) => loadLocale(lang)));
});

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

  it("does not leave translated values blank or as punctuation placeholders", () => {
    for (const [lang, dict] of Object.entries(LOCALES)) {
      for (const [key, value] of Object.entries(dict)) {
        expect(value.trim(), `${lang}:${key}`).not.toBe("");
        expect(value.trim(), `${lang}:${key}`).not.toBe("ー");
      }
    }
  });

  it("localizes compact-player and browse chrome in Japanese and Chinese", () => {
    expect(t("ja", "fs.connected")).toBe("接続済み");
    expect(t("ja", "brw.noLyrics")).toBe("この曲の同期歌詞はありません");
    expect(t("zh", "fs.searchSongs")).toBe("搜索歌曲");
    expect(t("zh", "brw.noLyrics")).toBe("此歌曲没有同步歌词");
  });

  it("interpolates legacy library import/export notes", () => {
    expect(t("es", "lib.importedMany", { n: 2 })).toBe("2 temas agregados");
    expect(t("fr", "lib.addedToPlaylistOne", { n: 1, name: "Favoris" })).toBe(
      "1 titre ajouté à « Favoris »",
    );
    expect(t("zh", "lib.exportedMany", { n: 3, file: "mix.m3u8" })).toBe(
      "已将 3 首曲目保存到 mix.m3u8",
    );
  });
});
