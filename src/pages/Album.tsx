import { useEffect, useMemo, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { artSrc, bridge, type QueueItem } from "../bridge";
import { useNowPlayingMeta } from "../useNowPlayingMeta";
import { formatDuration, formatTime } from "../lib";
import { useI18n } from "../i18n";
import ArtBackdrop from "../ArtBackdrop";


export default function Album() {
  const { t, lang } = useI18n();
  const { artist: artistParam = "", name = "" } = useParams();
  const fmtLong = (ms: number) => formatDuration(ms, lang);
  const artist = artistParam;
  const album = name;
  const [items, setItems] = useState<QueueItem[]>([]);
  const np = useNowPlayingMeta();
  const [arts, setArts] = useState<Record<string, string>>({});
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    setLoading(true);
    setError("");
    bridge
      .libraryTracks()
      .then((all) => {
        const mine = all.filter(
          (i) =>
            (i.track.artist || "Unknown Artist").trim().toLowerCase() === artist.trim().toLowerCase() &&
            (i.track.album || "Singles").trim().toLowerCase() ===
              album.trim().toLowerCase(),
        );
        setItems(mine);
        const urls = [...new Set(mine.map((i) => i.track.artworkUrl).filter(Boolean))];
        return Promise.all(urls.map((u) => artSrc(u).then((s) => [u, s] as const))).then(
          (pairs) => setArts(Object.fromEntries(pairs)),
        );
      })
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false));
  }, [artist, album]);

  const totalMs = useMemo(
    () => items.reduce((n, i) => n + i.track.durationMs, 0),
    [items],
  );
  const heroArt = items.map((i) => i.track.artworkUrl).find(Boolean) ?? "";
  const covers = useMemo(
    () => [...new Set(items.map((i) => i.track.artworkUrl).filter(Boolean))].slice(0, 4),
    [items],
  );

  const play = (index: number) => {
    setError("");
    bridge.playItems(items, index).catch((e) => setError(String(e)));
  };

  /* Album-level queue gestures: line the whole album up without giving
     up whatever is playing — same as the per-track context menu, times N. */
  const lineUp = (next: boolean) => {
    setError("");
    const paths = items
      .map((i) => i.path)
      .filter((p) => p && !/^(remote:|https?:)/i.test(p));
    if (paths.length === 0) return;
    bridge.queueLineUp(paths, next).catch((e) => setError(String(e)));
  };

  return (
    <div className="glass art art--album">
      <ArtBackdrop src={heroArt ? arts[heroArt] : undefined} />
      <div className="art__hero">
        {heroArt && arts[heroArt] && (
          <img className="art__heroBg" src={arts[heroArt]} alt="" aria-hidden />
        )}
        <div className="art__heroScrim" />
        <Link to="/albums" className="art__back">
          ← {t("lib.albums")}
        </Link>
        <div className="art__heroBody">
          <span className="art__kicker">{t("lib.album")}</span>
          <h1 className="art__name">{album === "Singles" ? t("lib.singles") : album}</h1>
          <span className="art__meta">
            <Link to={`/artist/${encodeURIComponent(artist)}`} className="tops__link">
              {artist === "Unknown Artist" ? t("lib.unknownArtist") : artist}
            </Link>{" "}
            · {items.length} {items.length === 1 ? t("lib.track") : t("lib.tracks")}
            {totalMs > 0 && ` · ${fmtLong(totalMs)}`}
          </span>
        </div>
        {items.length > 0 && (
          <span className="art__actions">
            <button className="art__playAll" onClick={() => play(0)}>
              ▸ {t("brw.play")}
            </button>
            <button
              className="art__radio"
              title={t("brw.playNext")}
              aria-label={t("brw.playNext")}
              onClick={() => lineUp(true)}
            >
              {t("brw.playNext")}
            </button>
            <button
              className="art__radio"
              title={t("brw.addToQueue")}
              aria-label={t("brw.addToQueue")}
              onClick={() => lineUp(false)}
            >
              {t("brw.addToQueue")}
            </button>
          </span>
        )}
        {covers.length > 1 && (
          <div className="art__collage" aria-hidden>
            {covers.map(
              (c) =>
                arts[c] && <img key={c} src={arts[c]} alt="" />,
            )}
          </div>
        )}
      </div>

      <div className="art__scroll">
        {loading && <span className="art__meta">{t("lib.scanning")}</span>}
        {error && <span className="art__meta">{error}</span>}
        {!loading && !error && items.length === 0 && (
          <span className="art__meta">{t("album.empty")}</span>
        )}
        {items.map((item, i) => {
          const current = np?.track?.id === item.track.id;
          return (
            <button
              key={item.track.id}
              className={`lib__row art__row ${current ? "lib__row--current" : ""}`}
              onClick={() => play(i)}
            >
              <span className="art__num">{i + 1}</span>
              <span className="lib__title">{item.track.title}</span>
              <span className="lib__sub">{item.track.artist || t("lib.unknownArtist")}</span>
              <span className="lib__dur">
                {item.track.durationMs ? formatTime(item.track.durationMs) : ""}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
