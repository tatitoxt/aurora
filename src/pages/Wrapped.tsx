import { useI18n } from "../i18n";
import { useEffect, useState } from "react";
import { Link, useLocation } from "react-router-dom";
import { bridge, subscribe, type Wrapped } from "../bridge";
import { monthLabel, wrappedModel } from "../wrapped";
import { ellipsize } from "../share";
import { formatDuration } from "../lib";

/** Monthly recap poster: hero numbers plus top-5 tracks and artists for
 * the current calendar month. */
export default function WrappedPage() {
  const { t, lang } = useI18n();
  const location = useLocation();
  const from = (location.state as { from?: string } | null)?.from;
  const [wrapped, setWrapped] = useState<Wrapped | null>(null);

  useEffect(() => {
    const refresh = () => {
      void bridge.getWrapped().then(setWrapped).catch(() => {});
    };
    refresh();
    return subscribe<boolean>("history", refresh);
  }, []);

  if (!wrapped) return <div className="glass" />;
  const m = wrappedModel(wrapped, lang);
  const fmtDur = (ms: number) => formatDuration(ms, lang);

  return (
    <div className="glass">
      <div className="settings">
        <div className="pagehead" style={{ padding: "0 0 4px" }}>
          <div className="pagehead__top">
            <span className="art__kicker">{t("stats.recap")}</span>
            <span className="pagehead__links">
              <Link to="/stats" state={{ from }} className="pagehead__link">
                {t("stats.title")}
              </Link>
            </span>
          </div>
          <h1 className="pagehead__name">{m.headline}</h1>
        </div>

        {wrapped.plays === 0 ? (
          <div className="field">
            <span>{t("wrapped.empty", { month: monthLabel(wrapped.month, lang) })}</span>
          </div>
        ) : (
          <>
            <div className="wrapped__hero">
              <em>{m.minutes}</em>
              <span>
                {m.plays} · {m.unique}
              </span>
            </div>

            <div className="stat-cards">
              <div className="stat-card">
                <em>{m.streak}</em>
                <span>{t("wrapped.streakLabel")}</span>
              </div>
              <div className="stat-card">
                <em title={wrapped.topTracks[0]?.name}>
                  {ellipsize(m.topTrack.split(" · ")[0], 18)}
                </em>
                <span>{t("wrapped.topTrack")}</span>
              </div>
              <div className="stat-card">
                <em title={wrapped.topArtists[0]?.name}>
                  {ellipsize(m.topArtist, 18)}
                </em>
                <span>{t("wrapped.topArtist")}</span>
              </div>
            </div>

            <div className="panel">
              <span>{t("wrapped.topTracks")}</span>
              <div className="tops">
                {wrapped.topTracks.map((track, i) => (
                  <div className="tops__row" key={`${track.name}-${i}`}>
                    <em>{i + 1}</em>
                    <div className="tops__meta">
                      <b>{track.name}</b>
                      <span>{track.sub}</span>
                    </div>
                    <span className="tops__n">
                      {track.plays}× · {fmtDur(track.ms)}
                    </span>
                  </div>
                ))}
              </div>
            </div>

            <div className="panel">
              <span>{t("wrapped.topArtists")}</span>
              <div className="tops">
                {wrapped.topArtists.map((artist, i) => (
                  <div className="tops__row" key={`${artist.name}-${i}`}>
                    <em>{i + 1}</em>
                    <div className="tops__meta">
                      <b>{artist.name}</b>
                    </div>
                    <span className="tops__n">
                      {artist.plays}× · {fmtDur(artist.ms)}
                    </span>
                  </div>
                ))}
              </div>
            </div>

            {wrapped.bestDay && (
              <div className="field">
                <span>{t("wrapped.bestDay", { day: m.bestDay })}</span>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
