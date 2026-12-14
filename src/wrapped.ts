import type { Wrapped } from "./bridge";
import { canonicalLocale, formatDuration } from "./lib";
import { t as translate } from "./i18n";
import { ellipsize } from "./share";

/** "2026-01" → localized month + year; falls back to the raw string. */
export function monthLabel(month: string, lang = "en"): string {
  const [y, m] = month.split("-").map(Number);
  if (!y || !m) return month;
  try {
    return new Intl.DateTimeFormat(canonicalLocale(lang), {
      month: "long",
      year: "numeric",
      timeZone: "UTC",
    }).format(new Date(Date.UTC(y, m - 1, 1)));
  } catch {
    return month;
  }
}

export interface WrappedModel {
  headline: string;
  minutes: string;
  plays: string;
  streak: string;
  unique: string;
  topTrack: string;
  topArtist: string;
  bestDay: string;
}

/** Text model the recap page and poster paint — pure, unit-tested. */
export function wrappedModel(w: Wrapped, lang = "en"): WrappedModel {
  const count = (n: number, one: "wrapped.tracksOne" | "wrapped.artistsOne" | "wrapped.playsOne", many: "wrapped.tracksMany" | "wrapped.artistsMany" | "wrapped.playsMany") =>
    translate(lang, n === 1 ? one : many, { n });
  return {
    headline: translate(lang, "wrapped.headline", { month: monthLabel(w.month, lang) }),
    minutes: formatDuration(w.totalMs, lang),
    plays: count(w.plays, "wrapped.playsOne", "wrapped.playsMany"),
    streak:
      w.streakDays > 1
        ? translate(lang, "wrapped.daysRow", { n: w.streakDays })
        : w.streakDays === 1
          ? translate(lang, "wrapped.oneDay")
          : "-",
    unique: `${count(w.uniqueTracks, "wrapped.tracksOne", "wrapped.tracksMany")} · ${count(w.uniqueArtists, "wrapped.artistsOne", "wrapped.artistsMany")}`,
    topTrack: w.topTracks[0]
      ? ellipsize(
          [w.topTracks[0].name, w.topTracks[0].sub]
            .filter(Boolean)
            .join(" · "),
          48,
        )
      : "-",
    topArtist: ellipsize(w.topArtists[0]?.name ?? "-", 40),
    bestDay: w.bestDay
      ? translate(lang, "wrapped.bestDayValue", {
          date: w.bestDay.date,
          plays: count(w.bestDay.plays, "wrapped.playsOne", "wrapped.playsMany"),
        })
      : "-",
  };
}
