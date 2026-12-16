import { useEffect, useMemo, useState } from "react";
import { useT } from "../../i18n";
import SearchPanel from "../../SearchPanel";
import { Person, Playlist, X } from "@phosphor-icons/react";
import { CATEGORIES, RECENT_SEARCHES_KEY } from "./types";
import { bridge, subscribe } from "../../bridge";
import type { PlaylistFile, QueueItem, QueueState } from "../../bridge";
import { formatTime } from "../../lib";

/** Search view: filter chips, recent searches, the provider-backed
    SearchPanel with a playlist aside, and the "Browse all" category
    grid on the empty state. */
export default function SearchView({
  q,
  setQ,
  sFilter,
  setSFilter,
  recentSearches,
  setRecentSearches,
  connected,
  refresh,
  pushSearch,
  openPlaylist,
  playlists,
  goArtist,
  goAlbum,
  queue,
  onLocalPlayed,
  fail,
}: {
  q: string;
  setQ: (s: string) => void;
  sFilter: "all" | "songs" | "artists" | "albums" | "playlists";
  setSFilter: (f: "all" | "songs" | "artists" | "albums" | "playlists") => void;
  recentSearches: string[];
  setRecentSearches: (s: string[]) => void;
  connected: Set<string | null>;
  refresh: () => void;
  pushSearch: (s: string) => void;
  openPlaylist: (p: PlaylistFile) => void;
  playlists: PlaylistFile[];
  goArtist: (name: string) => void;
  goAlbum: (artist: string, album: string, collectionId?: number) => void;
  queue: QueueState;
  onLocalPlayed: () => void;
  fail: (e: unknown) => void;
}) {
  const t = useT();
  const needle = q.trim().toLowerCase();
  /* Artist rows navigate rather than play, so they reflect the whole
     library — not just whatever happens to be queued. The scan is
     cached by the backend tag store and reloads when the watcher
     announces disk changes. Song rows stay queue-keyed because they
     play in place by queue index. */
  const [libTracks, setLibTracks] = useState<QueueItem[]>([]);
  useEffect(() => {
    let live = true;
    const load = () =>
      void bridge
        .libraryTracks()
        .then((ts) => live && setLibTracks(ts))
        .catch(() => {});
    load();
    const off = subscribe<number>("library", load);
    return () => {
      live = false;
      off();
    };
  }, []);
  /* Your library outranks the catalog, same as Spotify: a local-first
     player should find its own files before reaching out to providers.
     Deduped by path, capped — the catalog section below stays the
     discovery surface. */
  const localMatches = useMemo(() => {
    if (needle === "") return [];
    const seen = new Set<string>();
    const out: { idx: number; title: string; artist: string; album: string; dur: number }[] = [];
    queue.items.forEach((it, idx) => {
      if (out.length >= 6 || seen.has(it.path)) return;
      const hay = `${it.track.title} ${it.track.artist} ${it.track.album}`.toLowerCase();
      if (!hay.includes(needle)) return;
      seen.add(it.path);
      out.push({
        idx,
        title: it.track.title,
        artist: it.track.artist,
        album: it.track.album,
        dur: it.track.durationMs,
      });
    });
    return out;
  }, [needle, queue.items]);
  /* Artist matches rank by how many of their tracks are in the library;
     untagged files ("Unknown artist") never form an artist row. */
  const artistMatches = useMemo(() => {
    if (needle === "") return [];
    /* Group case-insensitively — the artist page matches tags the same
       way — and display the casing the library uses most. */
    const groups = new Map<string, Map<string, number>>();
    libTracks.forEach((it) => {
      const a = it.track.artist.trim();
      if (a === "" || a.toLowerCase() === "unknown artist") return;
      if (!a.toLowerCase().includes(needle)) return;
      const key = a.toLowerCase();
      const variants = groups.get(key) ?? new Map<string, number>();
      variants.set(a, (variants.get(a) ?? 0) + 1);
      groups.set(key, variants);
    });
    return [...groups.values()]
      .map((variants) => {
        const ranked = [...variants.entries()].sort((x, y) => y[1] - x[1]);
        const n = ranked.reduce((acc, [, c]) => acc + c, 0);
        return { name: ranked[0][0], n };
      })
      .sort((x, y) => y.n - x.n)
      .slice(0, 2);
  }, [needle, libTracks]);
  const showSongs = needle !== "" && (sFilter === "all" || sFilter === "songs");
  const showArtists = needle !== "" && (sFilter === "all" || sFilter === "artists");
  return (
<div className="brw__search">
  {q.trim() !== "" && (
    <span className="brw__chips seg seg--ghost">
      {(["all", "songs", "artists", "albums", "playlists"] as const).map((f) => (
        <button
          key={f}
          className={sFilter === f ? "on" : ""}
          onClick={() => setSFilter(f)}
        >
          {f === "all"
            ? t("brw.all")
            : f === "songs"
              ? t("srch.songs")
              : f === "artists"
                ? t("srch.artists")
                : f === "albums"
                  ? t("lib.albums")
                  : t("lib.playlists")}
        </button>
      ))}
    </span>
  )}
  {q.trim() === "" && recentSearches.length > 0 && (
    <div className="brw__rsearch">
      <span className="brw__kick">{t("brw.recentSearches")}</span>
      <div className="brw__rchips">
        {recentSearches.map((s) => (
          <span className="brw__rchipwrap" key={s}>
            <button
              className="brw__rchip"
              title={s}
              onClick={() => setQ(s)}
            >
              {s}
            </button>
            <button
              className="brw__rchipx"
              title={`${t("lib.delete")} — ${s}`}
              aria-label={`${t("lib.delete")} — ${s}`}
              onClick={() => {
                const next = recentSearches.filter((x) => x !== s);
                setRecentSearches(next);
                try {
                  localStorage.setItem(RECENT_SEARCHES_KEY, JSON.stringify(next));
                } catch {}
              }}
            >
              <X />
            </button>
          </span>
        ))}
        <button
          className="brw__rchip"
          title={t("lib.clear")}
          aria-label={t("lib.clear")}
          onClick={() => {
            setRecentSearches([]);
            try {
              localStorage.removeItem(RECENT_SEARCHES_KEY);
            } catch {}
          }}
        >
          <X />
        </button>
      </div>
    </div>
  )}
  <SearchPanel
    src="auto"
    label={(id) => id}
    connected={connected}
    onPlayed={() => {
      refresh();
      pushSearch(q);
    }}
    query={q}
    onQuery={setQ}
    songLimit={6}
    onArtist={goArtist}
    onAlbum={goAlbum}
    filter={sFilter === "playlists" ? "none" : sFilter}
    belowInput={
      ((showSongs && localMatches.length > 0) || (showArtists && artistMatches.length > 0)) ? (
        <div className="srch__local">
          <span className="srch__h">{t("srch.fromLibrary")}</span>
          <div className="lib lib--playlist">
            {showArtists && artistMatches.map((a) => (
              <div className="lib__row" key={`ar:${a.name}`}>
                <button
                  type="button"
                  className="lib__rowhit"
                  title={a.name}
                  aria-label={a.name}
                  onClick={() => goArtist(a.name)}
                />
                <span className="lib__title">
                  <Person size={13} weight="fill" style={{ marginRight: 6, verticalAlign: -2, opacity: 0.55 }} />
                  {a.name}
                </span>
                <span className="lib__sub">
                  {t("srch.artist")} · {a.n} {t("lib.tracks")}
                </span>
                <span className="lib__dur" />
              </div>
            ))}
            {showSongs && localMatches.map((m) => (
              <div className="lib__row" key={m.idx}>
                <button
                  type="button"
                  className="lib__rowhit"
                  title={`${m.title} — ${m.artist}`}
                  aria-label={`${m.title} — ${m.artist}`}
                  onClick={() => {
                    void bridge
                      .playQueueIndex(m.idx)
                      .then(() => onLocalPlayed())
                      .catch(fail);
                  }}
                />
                <span className="lib__title">{m.title}</span>
                <span className="lib__sub">
                  {m.artist}
                  {m.album ? ` · ${m.album}` : ""}
                </span>
                <span className="lib__dur">{m.dur ? formatTime(m.dur) : ""}</span>
              </div>
            ))}
          </div>
        </div>
      ) : null
    }
    aside={
      (sFilter === "all" || sFilter === "playlists") &&
      playlists.length > 0 ? (
        <>
          <span className="srch__h">{t("lib.playlists")}</span>
          <div className="srch__pllist">
            {playlists
              .filter((p) =>
                p.name
                  .toLowerCase()
                  .includes(q.trim().toLowerCase()),
              )
              .map((p) => (
              <button
                key={p.path}
                className="srch__pl"
                title={p.name}
                onClick={() => openPlaylist(p)}
              >
                <Playlist />
                <span>{p.name}</span>
              </button>
            ))}
          </div>
        </>
      ) : undefined
    }
  />
  {/* "Browse all" category grid under the search field, the
      same order Spotify uses on its empty search page. */}
  {q.trim() === "" && (
    <>
      <span className="brw__kick">{t("brw.browseAll")}</span>
      <div className="brw__cats">
        {CATEGORIES.map((c) => (
          <button
            key={c.k}
            className="brw__cat"
            style={{
              background: `linear-gradient(135deg, hsl(${c.hue} 62% 46%), hsl(${c.hue} 68% 27%))`,
            }}
            /* A stale chip filter would hide the catalog
               results this tile asks for. */
            onClick={() => {
              setQ(c.q);
              setSFilter("all");
            }}
            title={c.q}
          >
            <span className="brw__catname">{t(c.k)}</span>
          </button>
        ))}
      </div>
    </>
  )}
</div>
);
}
