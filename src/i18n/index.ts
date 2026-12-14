import { useCallback, useEffect, useState } from "react";
import { bridge, subscribe, type Settings } from "../bridge";
import en from "./en";

export const LANG_ORDER = [
  "en",
  "es",
  "pt",
  "fr",
  "de",
  "it",
  "ja",
  "zh",
  "ko",
] as const;
export type Lang = (typeof LANG_ORDER)[number];
export type MsgKey = keyof typeof en;
type Dict = Record<MsgKey, string>;

/** Shown in the language picker, in each locale's own name. */
export const LANG_NAMES: Record<Lang, string> = {
  en: "English",
  es: "Español",
  pt: "Português",
  fr: "Français",
  de: "Deutsch",
  it: "Italiano",
  ja: "\u65e5\u672c\u8a9e",
  zh: "\u4e2d\u6587",
  ko: "\ud55c\uad6d\uc5b4",
};

/* English stays in the startup chunk as the synchronous fallback. The other
   dictionaries are separate lazy chunks: shipping every language to every
   user costs startup parse time and memory even though only one is active. */
const dicts: Partial<Record<Lang, Dict>> = { en };
const loaders: Record<Exclude<Lang, "en">, () => Promise<Dict>> = {
  es: () => import("./es").then((m) => m.default),
  pt: () => import("./pt").then((m) => m.default),
  fr: () => import("./fr").then((m) => m.default),
  de: () => import("./de").then((m) => m.default),
  it: () => import("./it").then((m) => m.default),
  ja: () => import("./ja").then((m) => m.default),
  zh: () => import("./zh").then((m) => m.default),
  ko: () => import("./ko").then((m) => m.default),
};
const loading = new Map<Lang, Promise<Dict>>();
const supported = new Set<string>(LANG_ORDER);

/** Regional tags resolve to their base locale (`es_ES`/`es-ES` → `es`). */
export function canonicalLang(lang: string | null | undefined): Lang {
  const normalized = (lang ?? "en").replace(/_/g, "-").toLowerCase();
  if (supported.has(normalized)) return normalized as Lang;
  const base = normalized.split("-")[0];
  return supported.has(base) ? (base as Lang) : "en";
}

/** Load and cache one non-English dictionary. Concurrent language switches
    share the same in-flight import instead of duplicating requests. */
export function loadLocale(lang: string | null | undefined): Promise<Dict> {
  const code = canonicalLang(lang);
  const cached = dicts[code];
  if (cached) return Promise.resolve(cached);
  const existing = loading.get(code);
  if (existing) return existing;
  const promise = loaders[code as Exclude<Lang, "en">]()
    .then((dict) => {
      dicts[code] = dict;
      loading.delete(code);
      return dict;
    })
    .catch((e) => {
      loading.delete(code);
      throw e;
    });
  loading.set(code, promise);
  return promise;
}

function translationLocale(lang: string | null | undefined): Lang {
  const code = canonicalLang(lang);
  return dicts[code] ? code : "en";
}

/** Look up a message; falls back to English, then to the key itself.
 * `{name}` placeholders are filled from `vars`. */
export function t(
  lang: string | null | undefined,
  key: MsgKey,
  vars?: Record<string, string | number>,
): string {
  let s = dicts[translationLocale(lang)]?.[key] ?? en[key];
  if (vars) for (const [k, v] of Object.entries(vars)) s = s.replaceAll(`{${k}}`, () => String(v));
  return s;
}

/** Reactive locale state: reads settings.language once and follows the
 * settings event so the UI switches language live. The active language only
 * changes after its dictionary is loaded, so pure helpers using `t` never
 * see an unloaded non-English locale. */
export function useI18n() {
  const [lang, setLang] = useState<Lang>("en");
  useEffect(() => {
    let live = true;
    let request = 0;
    let sawSettingsEvent = false;
    const apply = (language: string) => {
      const id = ++request;
      const code = canonicalLang(language);
      void loadLocale(code)
        .catch(() => {})
        .then(() => {
          if (live && id === request) setLang(code);
        });
    };
    void bridge.getSettings().then((s) => {
      /* A live settings event is newer than this launch-time read even if
         the read resolves afterwards. */
      if (!sawSettingsEvent) apply(s.language);
    });
    const off = subscribe<Settings>("settings", (s) => {
      sawSettingsEvent = true;
      apply(s.language);
    });
    return () => {
      live = false;
      off();
    };
  }, []);
  return {
    lang,
    t: useCallback(
      (key: MsgKey, vars?: Record<string, string | number>) => t(lang, key, vars),
      [lang],
    ),
  };
}

/** Reactive translator shorthand for pages that do not need the locale. */
export function useT() {
  return useI18n().t;
}
