import { useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import {
  bridge,
  type QueueState,
  type Settings,
  type SettingsPatch,
} from "./bridge";
import { openShare } from "./ShareCard";
import { THEMES } from "./themes";
import { useT } from "./i18n";
import { PALETTE_EVENT } from "./paletteBus";

export { PALETTE_EVENT, openPalette } from "./paletteBus";

interface Item {
  id: string;
  label: string;
  hint?: string;
  run: () => void;
}

const SEARCH_LETTER_FOLDS: Record<string, string> = {
  ß: "ss",
  æ: "ae",
  œ: "oe",
  ø: "o",
  đ: "d",
  ł: "l",
  þ: "th",
  ð: "d",
};

/* Fold Latin accents without decomposing Hangul: Unicode NFD would split
   Korean syllables into jamo and make 해 appear inside unrelated syllables
   such as 했. Non-Latin writing systems stay byte-for-byte intact here. */
const foldSearchText = (value: string) =>
  Array.from(value.toLowerCase(), (ch) =>
    /[\u00e0-\u024f\u1e00-\u1eff]/.test(ch)
      ? ch.normalize("NFD").replace(/[\u0300-\u036f]/g, "")
      : ch,
  )
    .join("")
    .replace(/[ßæœøđłþð]/g, (ch) => SEARCH_LETTER_FOLDS[ch] ?? ch);

function fuzzyRaw(query: string, text: string): number {
  let score = 0;
  let ti = 0;
  let streak = 0;
  for (const ch of query) {
    const at = text.indexOf(ch, ti);
    if (at < 0) return -1;
    streak = at === ti ? streak + 1 : 0;
    score += 1 + streak * 2 - (at - ti) * 0.01;
    ti = at + 1;
  }
  return score;
}

/** Loose subsequence match; returns a score (higher is better) or -1.
    Exact case-insensitive matches outrank accent-folded approximations so
    typing an accented word cannot promote an unrelated accented label. */
export function fuzzy(query: string, text: string): number {
  const exact = fuzzyRaw(query.toLowerCase(), text.toLowerCase());
  if (exact >= 0) return exact + 1_000;
  return fuzzyRaw(foldSearchText(query), foldSearchText(text));
}

/** Ctrl/Cmd+K command palette: app commands plus every queued track. */
export default function Palette({
  initialOpen = false,
  onMount,
}: { initialOpen?: boolean; onMount?: () => void } = {}) {
  const [open, setOpen] = useState(initialOpen);
  const [query, setQuery] = useState("");
  const [sel, setSel] = useState(0);
  const [queue, setQueue] = useState<QueueState>({ items: [], currentIndex: null });
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const nav = useNavigate();
  const loc = useLocation();
  const tr = useT();

  useEffect(() => {
    onMount?.();
  }, [onMount]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen((o) => !o);
      }
    };
    const onCustom = () => setOpen(true);
    window.addEventListener("keydown", onKey);
    window.addEventListener(PALETTE_EVENT, onCustom);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener(PALETTE_EVENT, onCustom);
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setSel(0);
    void bridge.getQueue().then(setQueue).catch(() => {});
    inputRef.current?.focus();
  }, [open]);

  /* Read settings when a toggle runs, not when the palette renders. Besides
     keeping the closed palette free of settings IPC, this avoids acting on a
     partially loaded or stale object when the user hits Enter immediately. */
  const patchFresh = (build: (settings: Settings) => SettingsPatch) => {
    void bridge
      .getSettings()
      .then((current) => bridge.patchSettings(build(current)))
      .catch(() => {});
  };

  const close = () => setOpen(false);

  const items = useMemo<Item[]>(() => {
    const acts: Item[] = [
      { id: "play", label: tr("pal.playPause"), hint: tr("pal.hint.media"), run: () => void bridge.mediaControl("play-pause") },
      { id: "next", label: tr("pal.next"), hint: tr("pal.hint.media"), run: () => void bridge.mediaControl("next") },
      { id: "prev", label: tr("pal.previous"), hint: tr("pal.hint.media"), run: () => void bridge.mediaControl("previous") },
      {
        id: "seek-fwd",
        label: tr("pal.seekFwd"),
        hint: tr("pal.hint.local"),
        run: () =>
          void bridge.getNowPlaying().then((np) => bridge.seek(np.positionMs + 10_000)),
      },
      {
        id: "seek-back",
        label: tr("pal.seekBack"),
        hint: tr("pal.hint.local"),
        run: () =>
          void bridge
            .getNowPlaying()
            .then((np) => bridge.seek(Math.max(0, np.positionMs - 10_000))),
      },
      { id: "player", label: tr("pal.player"), hint: tr("pal.hint.nav"), run: () => nav("/") },
      // Share lives on the player route — the only place the card is mounted.
      ...(loc.pathname === "/"
        ? [{ id: "share", label: tr("pal.share"), hint: tr("pal.hint.card"), run: () => openShare() }]
        : []),
      { id: "library", label: tr("pal.library"), hint: tr("pal.hint.nav"), run: () => nav("/library") },
      { id: "stats", label: tr("pal.stats"), hint: tr("pal.hint.nav"), run: () => nav("/stats") },
      { id: "wrapped", label: tr("pal.wrapped"), hint: tr("pal.hint.nav"), run: () => nav("/wrapped") },
      { id: "viz", label: tr("pal.visualizer"), hint: tr("pal.hint.nav"), run: () => nav("/visualizer") },
      { id: "settings", label: tr("pal.settings"), hint: tr("pal.hint.nav"), run: () => nav("/settings") },
      { id: "sleep15", label: tr("pal.sleep15"), hint: tr("pal.hint.timer"), run: () => void bridge.setSleepTimer(15) },
      { id: "sleep30", label: tr("pal.sleep30"), hint: tr("pal.hint.timer"), run: () => void bridge.setSleepTimer(30) },
      { id: "sleep60", label: tr("pal.sleep60"), hint: tr("pal.hint.timer"), run: () => void bridge.setSleepTimer(60) },
      { id: "sleepeot", label: tr("pal.sleepEot"), hint: tr("pal.hint.timer"), run: () => void bridge.setSleepEndOfTrack(true) },
      {
        id: "sleepoff",
        label: tr("pal.sleepOff"),
        hint: tr("pal.hint.timer"),
        run: () => void bridge.setSleepTimer(null),
      },
      {
        id: "private",
        label: tr("pal.privateSession"),
        hint: tr("pal.hint.privacy"),
        run: () => patchFresh((current) => ({ privateSession: !current.privateSession })),
      },
      {
        id: "fullscreen",
        label: tr("pal.fullscreen"),
        hint: tr("pal.hint.window"),
        run: () =>
          void bridge.toggleFullscreen().then((on) => {
            nav(on ? "/fullscreen" : "/");
          }),
      },
      {
        id: "rescan",
        label: tr("pal.rescan"),
        hint: tr("pal.hint.library"),
        run: () => void bridge.scanLibrary(),
      },
      {
        id: "import",
        label: tr("pal.import"),
        hint: tr("pal.hint.library"),
        run: () =>
          void bridge
            .pickPlaylist()
            .then((p) => (p ? bridge.importPlaylist(p) : null)),
      },
      {
        id: "hud",
        label: tr("pal.hud"),
        hint: tr("pal.hint.window"),
        run: () => patchFresh((current) => ({ hudEnabled: !current.hudEnabled })),
      },
      {
        id: "dlyrics",
        label: tr("pal.deskLyrics"),
        hint: tr("pal.hint.window"),
        run: () => patchFresh((current) => ({ deskLyricsEnabled: !current.deskLyricsEnabled })),
      },
      {
        id: "lmode",
        label: tr("pal.lyricsMode"),
        hint: tr("pal.hint.lyrics"),
        run: () =>
          patchFresh((current) => ({
            lyricsMode: current.lyricsMode === "karaoke" ? "lines" : "karaoke",
          })),
      },
      {
        id: "video",
        label: tr("pal.videoBackdrop"),
        hint: tr("pal.hint.lyrics"),
        run: () => patchFresh((current) => ({ videoBackdrop: !current.videoBackdrop })),
      },
      ...THEMES.map((t) => ({
        id: `theme-${t.name}`,
        label: tr("pal.theme", { name: t.label }),
        hint: tr("pal.hint.theme"),
        run: () =>
          patchFresh((current) => ({ theme: { ...current.theme, name: t.name } })),
      })),
    ];
    const tracks: Item[] = queue.items.map((it, i) => ({
      id: `q-${i}`,
      label: tr("pal.playTrack", { title: it.track.title }),
      hint: it.track.artist,
      run: () => void bridge.playQueueIndex(i),
    }));
    const all = [...acts, ...tracks];
    // Cap the list here — keyboard selection must never reach a row the
    // user cannot see.
    if (!query.trim()) return all.slice(0, 40);
    return all
      .map((it) => ({ it, s: Math.max(fuzzy(query, it.label), fuzzy(query, it.hint ?? "") * 0.9) }))
      .filter((x) => x.s >= 0)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.it)
      .slice(0, 40);
  }, [query, queue, nav, loc.pathname, tr]);

  useEffect(() => {
    setSel(0);
  }, [query]);

  useEffect(() => {
    listRef.current
      ?.querySelector(".palette__item--sel")
      ?.scrollIntoView({ block: "nearest" });
  }, [sel]);

  if (!open) return null;

  const runItem = (i: number) => {
    const it = items[i];
    if (!it) return;
    close();
    it.run();
  };

  const onKey = (e: React.KeyboardEvent) => {
    // IME candidate selection uses the same Enter/arrow/Escape keys. Those
    // keydowns belong to the input method, never to palette navigation.
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape") close();
    else if (e.key === "ArrowDown") {
      e.preventDefault();
      setSel((s) => Math.min(s + 1, items.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSel((s) => Math.max(s - 1, 0));
    } else if (e.key === "Enter") {
      // A focused result button fires its own click — running `sel` here
      // too would trigger the wrong row (or a toggle twice).
      if ((e.target as HTMLElement).closest("button")) return;
      runItem(sel);
    }
  };

  return (
    <div className="palette-backdrop" onMouseDown={close}>
      <div className="palette" onMouseDown={(e) => e.stopPropagation()} onKeyDown={onKey}>
        <input
          ref={inputRef}
          className="palette__input"
          placeholder={tr("pal.placeholder")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <div className="palette__list" ref={listRef}>
          {items.length === 0 && <div className="palette__empty">{tr("pal.empty")}</div>}
          {items.map((it, i) => (
            <button
              key={it.id}
              className={`palette__item ${i === sel ? "palette__item--sel" : ""}`}
              onMouseEnter={() => setSel(i)}
              onFocus={() => setSel(i)}
              onClick={() => runItem(i)}
              tabIndex={-1}
            >
              <span>{it.label}</span>
              {it.hint && <span className="palette__hint">{it.hint}</span>}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
