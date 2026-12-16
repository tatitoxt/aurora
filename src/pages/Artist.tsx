import { useEffect, useMemo, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { artSrc, bridge, subscribe, type ArtistStats, type QueueItem } from "../bridge";
import { useNowPlayingMeta } from "../useNowPlayingMeta";
import { formatDuration, formatTime, metadataKey } from "../lib";
import { useI18n } from "../i18n";
import ArtBackdrop from "../ArtBackdrop";
import { startRadio } from "../autoplay";
import { isHidden } from "../hidden";


interface AlbumGroup {
  name: string;
  items: QueueItem[];
  art: string;
}

export default function Artist() {
  const { t, lang } = useI18n();
  const { name = "" } = useParams();
  const fmtLong = (ms: number) => formatDuration(ms, lang);
  // useParams already decodes — a second decodeURIComponent crashes on %.
  const artist = name;
  const [items, setItems] = useState<QueueItem[]>([]);
  const [stats, setStats] = useState<ArtistStats | null>(null);
  const np = useNowPlayingMeta();
  const [arts, setArts] = useState<Record<string, string>>({});
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let live = true;
    setLoading(true);
    setError("");
    const load = () =>
      bridge
        .libraryTracks()
        .then((all) => {
          if (!live) return undefined;
          const mine = all.filter(
            (i) =>
              metadataKey(i.track.artist || "Unknown Artist") === metadataKey(artist),
          );
          setItems(mine);
          // Convert file artwork paths once, keyed by raw artworkUrl.
          const urls = [...new Set(mine.map((i) => i.track.artworkUrl).filter(Boolean))];
          return Promise.all(urls.map((u) => artSrc(u).then((s) => [u, s] as const))).then(
            (pairs) => live && setArts(Object.fromEntries(pairs)),
          );
        })
        .catch((e) => live && setError(String(e)))
        .finally(() => live && setLoading(false));
    void load();
    /* The library watch announces disk changes; refresh so a track added
       or removed while the page is open appears without reopening it. */
    const off = subscribe<number>("library", () => void load());
    void bridge.getArtistStats(artist).then((s) => live && setStats(s)).catch(() => {});
    return () => {
      live = false;
      off();
    };
  }, [artist]);

  // History play counts keyed by title — artist_stats is per-artist and
  // untruncated (get_stats caps both top lists at 10).
  const playMap = useMemo(() => {
    const m = new Map<string, { plays: number; ms: number }>();
    for (const t of stats?.tracks ?? []) {
      m.set(metadataKey(t.name), { plays: t.plays, ms: t.ms });
    }
    return m;
  }, [stats]);

  // Popular first (history-ranked), then the rest alphabetically.
  const popular = useMemo(() => {
    return [...items].sort((a, b) => {
      const pa = playMap.get(metadataKey(a.track.title))?.plays ?? 0;
      const pb = playMap.get(metadataKey(b.track.title))?.plays ?? 0;
      return pb - pa || a.track.title.localeCompare(b.track.title);
    });
  }, [items, playMap]);

  const albums = useMemo<AlbumGroup[]>(() => {
    const by = new Map<string, QueueItem[]>();
    for (const i of items) {
      const k = i.track.album || "Singles";
      (by.get(k) ?? by.set(k, []).get(k)!).push(i);
    }
    return [...by.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([name, items]) => ({
        name,
        items,
        art: items.map((i) => i.track.artworkUrl).find(Boolean) ?? "",
      }));
  }, [items]);

  const totalPlays = stats && stats.plays > 0 ? stats : null;

  const play = (list: QueueItem[], index: number) => {
    setError("");
    bridge.playItems(list, index).catch((e) => setError(String(e)));
  };

  // Up to 4 distinct covers for the hero background + collage.
  const covers = useMemo(
    () => [...new Set(items.map((i) => i.track.artworkUrl).filter(Boolean))].slice(0, 4),
    [items],
  );
  const heroArt = covers[0];

  return (
    <div className="glass art">
      <ArtBackdrop src={heroArt ? arts[heroArt] : undefined} />
      <div className="art__hero">
        {heroArt && arts[heroArt] && (
          <img className="art__heroBg" src={arts[heroArt]} alt="" aria-hidden />
        )}
        <div className="art__heroScrim" />
        <Link to="/library" className="art__back">
          ← {t("nav.library")}
        </Link>
        <div className="art__heroBody">
          <span className="art__kicker">{t("srch.artist")}</span>
          <h1 className="art__name">{artist}</h1>
          <span className="art__meta">
            {items.length} {items.length === 1 ? t("lib.track") : t("lib.tracks")}
            {totalPlays ? ` · ${totalPlays.plays} ${totalPlays.plays === 1 ? t("brw.playsOne") : t("brw.plays")} · ${fmtLong(totalPlays.totalMs)}` : ""}
          </span>
        </div>
        {items.length > 0 && (
          <span className="art__actions">
            <button className="art__playAll" onClick={() => play(popular, 0)}>
              ▸ {t("brw.play")}
            </button>
            <button
              className="art__radio"
              title={t("art.radioHint")}
              onClick={() => {
                setError("");
                // Radio starts from the first popular song the listener
                // did not hide — hiding is a taste signal, and the button
                // picks the seed algorithmically rather than the listener
                // choosing that exact song.
                const seed = popular.find((it) => !isHidden(it.path)) ?? popular[0];
                if (!seed) return;
                startRadio(seed).catch((e) => setError(String(e)));
              }}
            >
              {t("art.radio")}
            </button>
          </span>
        )}
        {covers.length > 1 && (
          <div className="art__collage">
            {covers.map((u) =>
              arts[u] ? <img key={u} src={arts[u]} alt="" aria-hidden /> : null,
            )}
          </div>
        )}
      </div>

      <div className="art__scroll">
        {error && <span className="license-bad">{error}</span>}
        {!loading && !error && items.length === 0 && (
          <span className="field">{t("artist.empty", { artist })}</span>
        )}

        {popular.length > 0 && (
          <>
            <h2 className="art__h">{t("artist.popular")}</h2>
            <div className="lib">
              {popular.map((item, i) => {
                const current = np?.track?.id === item.track.id;
                return (
                  <button
                    key={item.path || item.track.id}
                    className={`lib__row art__row ${current ? "lib__row--current" : ""}`}
                    onClick={() => play(popular, i)}
                  >
                    <span className="art__num">{current && np?.status === "playing" ? "▸" : i + 1}</span>
                    <span className="lib__title">{item.track.title}</span>
                    <span className="lib__sub">
                      {item.track.album === "Singles" ? t("lib.singles") : item.track.album}
                      {playMap.get(metadataKey(item.track.title))
                        ? ` · ${playMap.get(metadataKey(item.track.title))!.plays}×`
                        : ""}
                    </span>
                    <span className="lib__dur">
                      {item.track.durationMs ? formatTime(item.track.durationMs) : ""}
                    </span>
                  </button>
                );
              })}
            </div>
          </>
        )}

        {albums.length > 0 && (
          <>
            <h2 className="art__h">{t("lib.albums")}</h2>
            <div className="art__albums">
              {albums.map((a) => (
                <button key={a.name} className="art__album" onClick={() => play(a.items, 0)}>
                  {a.art && arts[a.art] ? (
                    <img
                      className="art__albumCover"
                      src={arts[a.art]}
                      alt=""
                      loading="lazy"
                      decoding="async"
                    />
                  ) : (
                    <span className="art__albumCover art__albumCover--ph" />
                  )}
                  <span className="art__albumName">{a.name === "Singles" ? t("lib.singles") : a.name}</span>
                  <span className="art__albumSub">
                    {a.items.length} {a.items.length === 1 ? t("lib.track") : t("lib.tracks")}
                  </span>
                </button>
              ))}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
