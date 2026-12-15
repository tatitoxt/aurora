import { useEffect, useState } from "react";
import { AmazonLogo, AppleLogo, ArrowUpRight, SpotifyLogo, SoundcloudLogo, TidalLogo, YoutubeLogo } from "@phosphor-icons/react";
import { bridge, subscribe, type ExtStatus } from "./bridge";
import { useT } from "./i18n";

const services = [
  { name: "Spotify", url: "https://open.spotify.com", host: "open.spotify.com", icon: SpotifyLogo },
  { name: "Apple Music", url: "https://music.apple.com", host: "music.apple.com", icon: AppleLogo },
  { name: "YouTube Music", url: "https://music.youtube.com", host: "music.youtube.com", icon: YoutubeLogo },
  { name: "SoundCloud", url: "https://soundcloud.com", host: "soundcloud.com", icon: SoundcloudLogo },
  { name: "Tidal", url: "https://listen.tidal.com", host: "listen.tidal.com", icon: TidalLogo },
  { name: "Amazon Music", url: "https://music.amazon.com", host: "music.amazon.", icon: AmazonLogo },
];

/** Service accounts and playlists stay in their own tabs. The extension
 * reports the active song and routes transport commands back to that tab. */
export default function BrowserSources({ compact = false }: { compact?: boolean }) {
  const t = useT();
  const native = bridge.isTauri();
  const [status, setStatus] = useState<ExtStatus | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!native) return;
    let live = true;
    const apply = (next: ExtStatus | null) => {
      if (live) setStatus(next);
    };
    // The backend emits ext-status when bridge tabs/providers change. Load
    // the initial snapshot explicitly, then stay event-driven instead of
    // polling the bridge every few seconds while this settings panel sits open.
    const off = subscribe<ExtStatus | null>("ext-status", apply);
    void bridge.getExtStatus().then(apply).catch(() => apply(null));
    return () => {
      live = false;
      off();
    };
  }, [native]);
  const connected = status !== null && status.tabs > 0;
  return (
    <div className={`sources ${compact ? "sources--compact" : ""}`}>
      <div className="sources__heading">
        <h2>{t("sources.heading")}</h2>
        <span className="sources__status" role="status">
          {connected && <i className="srcdot" />}
          {native ? t(connected ? "sources.live" : "sources.waiting") : t("sources.demo")}
        </span>
      </div>
      <div className="sources__grid">
        {services.map((service) => {
          const active = connected && status.provider?.startsWith(service.host);
          return (
            <button
              key={service.name}
              className={`sources__service ${active ? "sources__service--active" : ""}`}
              title={t("sources.open", { name: service.name })}
              onClick={() => {
                setError("");
                void bridge.openUrl(service.url).catch((err) => setError(String(err)));
              }}
            >
              <service.icon size={22} weight="fill" />
              <span>{service.name}</span>
              {active ? <i className="srcdot" /> : <ArrowUpRight size={14} />}
            </button>
          );
        })}
      </div>
      {!compact && <p className="sources__note">{t("sources.playlists")}</p>}
      <details className="sources__setup">
        <summary>{t("sources.setup")}</summary>
        <p>{t("fs.extHint")}</p>
        <p>{t("onb.chromiumHelp")}</p>
        <p>{t("onb.firefoxHelp")}</p>
        <div className="sources__browseractions">
          {native ? (
            <>
              <button className="pagehead__link" title={t("onb.chromiumHelp")} onClick={() => {
                setError("");
                void bridge.openExtensionFolder("chromium").catch((err) => setError(String(err)));
              }}>{t("onb.chromiumAction")}</button>
              <button className="pagehead__link" title={t("onb.firefoxHelp")} onClick={() => {
                setError("");
                void bridge.openExtensionFolder("firefox").catch((err) => setError(String(err)));
              }}>{t("onb.firefoxAction")}</button>
            </>
          ) : (
            <>
              <a href="noctbeat-bridge-chromium.zip" download className="pagehead__link" title={t("onb.chromiumHelp")}>{t("onb.chromiumAction")}</a>
              <a href="noctbeat-bridge-firefox.zip" download className="pagehead__link" title={t("onb.firefoxHelp")}>{t("onb.firefoxAction")}</a>
            </>
          )}
        </div>
      </details>
      {error && <p className="license-bad" role="alert">{error}</p>}
    </div>
  );
}
