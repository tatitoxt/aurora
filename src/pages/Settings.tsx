import { useEffect, useRef, useState, type ReactNode, type CSSProperties } from "react";
import { Link } from "react-router-dom";
import {
  AppWindow,
  Info,
  Key,
  Palette,
  PlayCircle,
  PlugsConnected,
  TextT,
  Waveform,
} from "@phosphor-icons/react";
import { branding } from "../branding";
import { isLinux } from "../lib";
import { LANG_NAMES, useT, type MsgKey } from "../i18n";
import { LYRIC_ANIMS } from "../lyricanim";
import { THEMES, presetVar } from "../themes";
import {
  bridge,
  subscribe,
  DEFAULT_SETTINGS,
  EQ_FREQS,
  EQ_PRESETS,
  type LicenseState,
  type ListenStatus,
  type NowPlaying,
  type Settings,
} from "../bridge";
import BrowserSources from "../BrowserSources";
import { ShortcutsTable } from "../ShortcutsHelp";
import { setLicenseState, usePremiumStatus } from "../premium";
import { premiumCheckoutUrl } from "../PremiumLock";

function formatListenCode(code: string) {
  return code.length > 4 ? `${code.slice(0, 4)}-${code.slice(4)}` : code;
}

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    try {
      const el = document.createElement("textarea");
      el.value = text;
      el.setAttribute("readonly", "");
      el.style.cssText = "position:fixed;left:-999px;top:0;opacity:0";
      document.body.appendChild(el);
      el.select();
      const ok = document.execCommand("copy");
      el.remove();
      return ok;
    } catch {
      return false;
    }
  }
}

export default function Settings() {
  const t = useT();
  const premium = usePremiumStatus();
  const checkout = premiumCheckoutUrl(branding);
  const [s, setS] = useState<Settings>(DEFAULT_SETTINGS);
  const [outputs, setOutputs] = useState<string[]>([]);
  const [license, setLicense] = useState<LicenseState>({ state: "unlicensed" });
  const [key, setKey] = useState("");
  const [importErr, setImportErr] = useState("");
  const [activating, setActivating] = useState(false);
  const activate = () => {
    if (activating || !key.trim()) return;
    setActivating(true);
    bridge.activateLicense(key.trim())
      .then((lic) => {
        setLicense(lic);
        setLicenseState(lic);
      })
      .finally(() => setActivating(false));
  };
  const [profileName, setProfileName] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [np, setNp] = useState<NowPlaying | null>(null);
  const [lst, setLst] = useState<ListenStatus | null>(null);
  const [joinAddr, setJoinAddr] = useState("");
  const [joinErr, setJoinErr] = useState("");
  const [copiedListen, setCopiedListen] = useState<"code" | "link" | null>(null);
  const listenCopyTimer = useRef<number | null>(null);

  useEffect(() => () => {
    if (listenCopyTimer.current !== null) window.clearTimeout(listenCopyTimer.current);
  }, []);

  const copyListen = (kind: "code" | "link", text: string | null) => {
    if (!text) return;
    void copyText(text).then((ok) => {
      if (!ok) return;
      setCopiedListen(kind);
      if (listenCopyTimer.current !== null) window.clearTimeout(listenCopyTimer.current);
      listenCopyTimer.current = window.setTimeout(() => setCopiedListen(null), 1600);
    });
  };

  useEffect(() => {
    void bridge.getNowPlaying().then(setNp).catch(() => {});
    return subscribe<NowPlaying>("now-playing", setNp);
  }, []);

  useEffect(() => {
    void bridge.listenStatus().then(setLst).catch(() => {});
    return subscribe<ListenStatus>("listen", setLst);
  }, []);

  const joinSession = () => {
    const addr = joinAddr.trim();
    if (!addr) return;
    setJoinErr("");
    bridge.listenJoin(addr).then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)));
  };

  useEffect(() => {
    Promise.all([
      bridge.getSettings(),
      bridge.getLicenseState(),
      bridge.listOutputs(),
    ]).then(([st, lic, outs]) => {
      setS(st);
      setLicense(lic);
      setLicenseState(lic);
      setOutputs(outs);
      setLoaded(true);
    });
  }, []);

  // Other surfaces (palette, tray, HUD pin) also save settings — keep the
  // form's copy current or the next save would silently undo them. Each
  // updateSettings echoes a `settings` event back, so echoes of our own
  // saves are skipped: an older save's echo arriving mid-typing would
  // revert newer characters.
  const ownSaves = useRef<Settings[]>([]);
  useEffect(
    () =>
      subscribe<Settings>("settings", (inc) => {
        const i = ownSaves.current.findIndex(
          (o) => JSON.stringify(o) === JSON.stringify(inc),
        );
        if (i >= 0) {
          ownSaves.current.splice(i, 1);
          return;
        }
        setS(inc);
      }),
    [],
  );

  const save = (next: Settings) => {
    setS(next);
    ownSaves.current.push(next);
    if (ownSaves.current.length > 20) ownSaves.current.shift();
    void bridge.updateSettings(next);
  };
  const patch = (p: Partial<Settings>) => save({ ...s, ...p });

  const saveAsProfile = () => {
    const name = profileName.trim();
    if (!name) return;
    setProfileName("");
    void bridge.saveProfile(name);
  };

  if (!loaded) return <div className="glass" />;

  const groups: Array<{ id: string; label: string; icon: ReactNode }> = [
    { id: "lyrics", label: t("set.grp.lyrics"), icon: <TextT /> },
    { id: "look", label: t("set.grp.look"), icon: <Palette /> },
    { id: "sound", label: t("set.grp.sound"), icon: <Waveform /> },
    { id: "play", label: t("set.grp.play"), icon: <PlayCircle /> },
    { id: "sources", label: t("set.grp.sources"), icon: <PlugsConnected /> },
    { id: "windows", label: t("set.grp.windows"), icon: <AppWindow /> },
    { id: "license", label: t("set.grp.license"), icon: <Key /> },
    { id: "about", label: t("set.grp.about"), icon: <Info /> },
  ];
  const jump = (id: string) =>
    document
      .querySelector(`[data-setgrp="${id}"]`)
      ?.scrollIntoView({ block: "start", behavior: "smooth" });
  /* Turning a premium surface on is gated; turning one off never is —
     a free user must always be able to dismiss an overlay that is
     already open. */
  const premiumOnly = (enabled: boolean, fn: () => void) => () => {
    if (premium === "free" && !enabled) jump("license");
    else fn();
  };

  return (
    <div className="glass settings-shell">
      <div className="settings">
        <div className="pagehead settings__head">
          <div className="pagehead__top">
            <span className="settings__brand">{branding.productName}</span>
            <span className="pagehead__links">
              <Link to="/" className="pagehead__link">
                {t("nav.back")}
              </Link>
            </span>
          </div>
          <h1 className="pagehead__name">{t("set.title")}</h1>
        </div>

        <nav className="setnav" aria-label={t("set.title")}>
          {groups.map((g) => (
            <button key={g.id} className="setnav__pill" aria-label={g.label} title={g.label} onClick={() => jump(g.id)}>
              {g.icon}
              <span>{g.label}</span>
            </button>
          ))}
        </nav>

        <div className="settings__content">
        <section className="setblock" data-setgrp="lyrics">
          <span className="setghead">
            <TextT />
            {t("set.grp.lyrics")}
          </span>
        <div className="setgroup">
        <div className="row">
          <span>{t("set.lyrics")}</span>
          <div className="seg">
            <button
              className={s.lyricsMode === "lines" ? "on" : ""}
              onClick={() => patch({ lyricsMode: "lines" })}
            >
              {t("set.lines")}
            </button>
            <button
              className={s.lyricsMode === "karaoke" ? "on" : ""}
              onClick={() => patch({ lyricsMode: "karaoke" })}
            >
              {t("set.karaoke")}
            </button>
          </div>
        </div>

        {s.lyricsMode === "karaoke" && (
          <div className="row">
            <span>{t("set.lyricAnim")}</span>
            <select
              value={s.lyricAnim}
              onChange={(e) => patch({ lyricAnim: e.target.value })}
            >
              {LYRIC_ANIMS.map((a) => (
                <option key={a} value={a}>
                  {t(`anim.${a}` as MsgKey)}
                </option>
              ))}
            </select>
          </div>
        )}

        {s.lyricsMode === "karaoke" && (
          <div className="row">
            <span>{t("set.videoBackdrop")}</span>
            <button
              className={`toggle ${s.videoBackdrop ? "on" : ""}`}
              aria-label={t("set.videoBackdrop")}
              onClick={premiumOnly(s.videoBackdrop, () => patch({ videoBackdrop: !s.videoBackdrop }))}
            />
          </div>
        )}

        <div className="row">
          <span>{t("set.ambientBg")}</span>
          <button
            className={`toggle ${s.ambientBg ? "on" : ""}`}
            aria-label={t("set.ambientBg")}
            onClick={() => patch({ ambientBg: !s.ambientBg })}
          />
        </div>

        {!isLinux() && (
          <div className="row">
            <span>{t("set.transparentBg")}</span>
            <button
              className={`toggle ${s.transparentBg ? "on" : ""}`}
              aria-label={t("set.transparentBg")}
              onClick={() => patch({ transparentBg: !s.transparentBg })}
            />
          </div>
        )}

        <div className="field">
          <span>{t("set.glassOpacity")}</span>
          <input
            type="range"
            min={15}
            max={100}
            step={1}
            value={s.glassOpacity}
            aria-label={t("set.glassOpacity")}
            onChange={(e) => patch({ glassOpacity: Number(e.target.value) })}
          />
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="look">
          <span className="setghead">
            <Palette />
            {t("set.grp.look")}
          </span>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.theme")}</span>
          <div className="themegal">
            {THEMES.map((th) => (
              <button
                key={th.name}
                className={`themechip ${s.theme.name === th.name ? "on" : ""}`}
                onClick={() => patch({ theme: { ...s.theme, name: th.name } })}
              >
                <span
                  className="themechip__sw"
                  style={
                    {
                      background: presetVar(th.name, "--bg"),
                      "--sw-tone": presetVar(th.name, "--accent2"),
                    } as CSSProperties
                  }
                />
                <span className="themechip__nm">{th.label}</span>
              </button>
            ))}
          </div>
        </div>
        <div className="row row--tight">
          <div className="field">
            <span>{t("set.accent")}</span>
            <input
              type="color"
              value={s.theme.accent ?? presetVar(s.theme.name, "--accent")}
              onChange={(e) => patch({ theme: { ...s.theme, accent: e.target.value } })}
            />
          </div>
          <div className="field">
            <span>{t("set.accent2")}</span>
            <input
              type="color"
              value={s.theme.accent2 ?? presetVar(s.theme.name, "--accent2")}
              onChange={(e) => patch({ theme: { ...s.theme, accent2: e.target.value } })}
            />
          </div>
        </div>
        <div className="row">
          <span>{t("set.dynAccent")}</span>
          <button
            className={`toggle ${s.theme.dynamic ? "on" : ""}`}
            aria-label={t("set.dynAccent")}
            onClick={() => patch({ theme: { ...s.theme, dynamic: !s.theme.dynamic } })}
          />
        </div>

        <div className="row">
          <span>{t("set.shareTheme")}</span>
          <span className="seg">
            <button
              onClick={() =>
                void bridge
                  .pickThemeExport(s.theme.name)
                  .then((p) => p && bridge.exportTheme(p))
              }
            >
              {t("set.export")}
            </button>
            <button
              onClick={() =>
                void bridge.pickThemeImport().then((p) => {
                  if (!p) return;
                  bridge
                    .importTheme(p)
                    .then((th) => patch({ theme: { ...s.theme, ...th } }))
                    .catch((e) => setImportErr(String(e)));
                })
              }
            >
              {t("set.import")}
            </button>
          </span>
        </div>
        {importErr && <div className="set__err">{importErr}</div>}

        </div>
        </section>

        <section className="setblock" data-setgrp="sound">
          <span className="setghead">
            <Waveform />
            {t("set.grp.sound")}
          </span>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.eq")}</span>
          <div className="seg">
            {[...Object.keys(EQ_PRESETS), "custom"].map((p) => (
              <button
                key={p}
                className={s.eqPreset === p ? "on" : ""}
                onClick={() => {
                  if (p === "custom") return;
                  const bands = EQ_PRESETS[p];
                  setS({ ...s, eqPreset: p, eqBands: bands });
                  void bridge.setEq(p, bands);
                }}
              >
                {p[0].toUpperCase() + p.slice(1)}
              </button>
            ))}
          </div>
          <div className="eq-bands">
            {EQ_FREQS.map((freq, i) => (
              <label key={freq} className="eq-band">
                <input
                  type="range"
                  min={-18}
                  max={18}
                  step={0.5}
                  value={s.eqBands[i] ?? 0}
                  onChange={(e) => {
                    const bands = EQ_FREQS.map((_, j) =>
                      j === i ? Number(e.target.value) : (s.eqBands[j] ?? 0),
                    );
                    setS({ ...s, eqPreset: "custom", eqBands: bands });
                    void bridge.setEq("custom", bands);
                  }}
                />
                <span>{freq >= 1000 ? `${freq / 1000}k` : freq}</span>
                <em>{(s.eqBands[i] ?? 0).toFixed(1)}</em>
              </label>
            ))}
          </div>
        </div>

        <div className="field">
          <span>{t("set.profiles")}</span>
          {s.profiles.length > 0 && (
            <div className="profiles">
              {s.profiles.map((p) => (
                <div
                  key={p.id}
                  className={`profile ${s.activeProfile === p.id ? "on" : ""}`}
                >
                  <button
                    className="profile__name"
                    title={`${p.theme.name} · ${p.eqPreset}`}
                    onClick={() => void bridge.applyProfile(p.id)}
                  >
                    {p.name}
                  </button>
                  <button
                    className="profile__del"
                    aria-label={`${t("set.deleteProfile")} ${p.name}`}
                    onClick={() => void bridge.deleteProfile(p.id)}
                  >
                    ×
                  </button>
                </div>
              ))}
            </div>
          )}
          <div className="profile__save">
            <input
              type="text"
              placeholder={t("set.profileName")}
              value={profileName}
              onChange={(e) => setProfileName(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && saveAsProfile()}
            />
            <button disabled={!profileName.trim()} onClick={saveAsProfile}>
              {t("set.saveCurrent")}
            </button>
          </div>
          {s.profiles.length === 0 && (
            <span className="share__note">
              {t("set.profilesNote")}
            </span>
          )}
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="play">
          <span className="setghead">
            <PlayCircle />
            {t("set.grp.play")}
          </span>
        <div className="setgroup">
        {outputs.length > 0 && (
          <div className="field">
            <span>{t("set.audioOutput")}</span>
            <select
              value={s.audioOutput ?? ""}
              onChange={(e) => {
                const name = e.target.value || null;
                setS({ ...s, audioOutput: name });
                void bridge.setOutputDevice(name);
              }}
            >
              <option value="">{t("set.systemDefault")}</option>
              {outputs.map((o) => (
                <option key={o} value={o}>
                  {o}
                </option>
              ))}
            </select>
          </div>
        )}

        <div className="field">
          <span>
            Crossfade · {s.crossfadeMs > 0 ? `${(s.crossfadeMs / 1000).toFixed(1)}s` : t("set.off")}
          </span>
          <input
            type="range" min={0} max={12000} step={500} value={s.crossfadeMs}
            onChange={(e) => patch({ crossfadeMs: +e.target.value })}
          />
        </div>

        <div className="field">
          <span>{t("set.sleepTimer")}</span>
          <select
            value={s.sleepTimerEndsMs === null ? "" : "armed"}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "armed") return;
              void bridge.setSleepTimer(v === "" ? null : Number(v));
            }}
          >
            <option value="">{t("set.off")}</option>
            {s.sleepTimerEndsMs !== null && <option value="armed">{t("set.armed")}</option>}
            <option value="15">{t("set.minutes15")}</option>
            <option value="30">{t("set.minutes30")}</option>
            <option value="45">{t("set.minutes45")}</option>
            <option value="60">{t("set.minutes60")}</option>
            <option value="90">{t("set.minutes90")}</option>
          </select>
          {s.sleepTimerEndsMs !== null && (
            <span className="share__note">
              {t("set.pausesAt")} {new Date(s.sleepTimerEndsMs).toLocaleTimeString()}
            </span>
          )}
        </div>
        <div className="row">
          <span>{t("set.resumeOnLaunch")}</span>
          <button
            className={`toggle ${s.resumeOnLaunch ? "on" : ""}`}
            aria-label={t("set.resumeOnLaunch")}
            onClick={() => patch({ resumeOnLaunch: !s.resumeOnLaunch })}
          />
        </div>
        <div className="row">
          <span>{t("set.notifyTrack")}</span>
          <button
            className={`toggle ${s.notifyTrackChange ? "on" : ""}`}
            aria-label={t("set.notifyTrack")}
            onClick={() => patch({ notifyTrackChange: !s.notifyTrackChange })}
          />
        </div>
        {branding.discordClientId !== "" && (
          <div className="row">
            <span>{t("set.discordRpc")}</span>
            <button
              className={`toggle ${s.discordRpc ? "on" : ""}`}
              aria-label={t("set.discordRpc")}
              onClick={() => patch({ discordRpc: !s.discordRpc })}
            />
          </div>
        )}

        <div className="field">
          <span>{t("sc.title")}</span>
          <span className="license-note">{t("sc.hint")}</span>
          <ShortcutsTable />
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="sources">
          <span className="setghead">
            <PlugsConnected />
            {t("set.grp.sources")}
          </span>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.musicFolder")}</span>
          <input
            type="text"
            placeholder="~/Music"
            value={s.musicDir ?? ""}
            onChange={(e) => patch({ musicDir: e.target.value || null })}
          />
        </div>

        <div className="field">
          <span>{t("set.sources")}</span>
          <span className="share__note">
            {np?.source?.includes(".") ? (
              <>
                <span className="srcdot" /> {t("set.sourceLive")} · {np.source}
              </>
            ) : np?.source === "local" || np?.source === "demo" ? (
              <>{branding.productName} · {np.source}</>
            ) : (
              <>{t("set.sourceSys")}{np?.source ? ` · ${np.source}` : ""}</>
            )}
          </span>
          {!np?.source?.includes(".") && (
            <span className="share__note">{t("set.sourceHint")}</span>
          )}
          <BrowserSources />
        </div>

        <div className="field">
          <span>{t("set.listen")}</span>
          {lst?.hosting ? (
            <>
              <span className="share__note">
                <span className="srcdot" /> {t("set.listenHosting")}
                {lst.peers > 0 ? ` · ${lst.peers} ${t("set.listenPeers")}` : ""}
              </span>
              {lst.hostTransport === "web" && lst.hostKey ? (
                <div className="listen__share">
                  <div className="listen__codebox">
                    <span>{t("set.listenCode")}</span>
                    <strong>{formatListenCode(lst.hostKey)}</strong>
                  </div>
                  <div className="listen__copyrow">
                    <button
                      title={t("set.listenCopyCode")}
                      onClick={() => copyListen("code", lst.hostKey ? formatListenCode(lst.hostKey) : null)}
                    >
                      {copiedListen === "code" ? t("set.listenCopied") : t("set.listenCopyCode")}
                    </button>
                    <button
                      title={lst.hostAddr ?? undefined}
                      onClick={() => copyListen("link", lst.hostAddr)}
                    >
                      {copiedListen === "link" ? t("set.listenCopied") : t("set.listenCopyLink")}
                    </button>
                  </div>
                </div>
              ) : (
                <span className="share__note">
                  {lst.hostAddr ? lst.hostAddr : t("set.listenNoAddr")}
                </span>
              )}
              {lst.lastError && <span className="share__note">{lst.lastError}</span>}
              <div className="seg">
                <button onClick={() => bridge.listenHostStop().then(setLst)}>
                  {t("set.listenStop")}
                </button>
              </div>
            </>
          ) : lst?.following ? (
            <>
              <span className="share__note">
                <span className="srcdot" /> {t("set.listenFollowing")}
                {lst.hostName ? ` ${lst.hostName}` : ""} · {lst.following}
              </span>
              {lst.missingTrack && (
                <span className="share__note">
                  {t("set.listenMissing")}: {lst.missingTrack}
                </span>
              )}
              {lst.lastError && <span className="share__note">{lst.lastError}</span>}
              <div className="seg">
                <button onClick={() => bridge.listenLeave().then(setLst)}>
                  {t("set.listenLeave")}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="listen__row">
                <input
                  type="text"
                  placeholder={t("set.listenAddrPh")}
                  value={joinAddr}
                  onChange={(e) => setJoinAddr(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && joinSession()}
                />
                <div className="seg">
                  <button disabled={!joinAddr.trim()} onClick={joinSession}>
                    {t("set.listenJoin")}
                  </button>
                  <button onClick={() => bridge.listenHostStart().then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)))}>
                    {t("set.listenHost")}
                  </button>
                  <button onClick={() => bridge.listenHostStart(undefined, true).then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)))}>
                    {t("set.listenHostWeb")}
                  </button>
                </div>
              </div>
              <span className="share__note">{t("set.listenJoinHint")}</span>
              {joinErr && (
                <span className="share__note">
                  {t("set.listenErr")} — {joinErr}
                </span>
              )}
            </>
          )}
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="windows">
          <span className="setghead">
            <AppWindow />
            {t("set.grp.windows")}
          </span>
        <div className="setgroup">
        <div className="row">
          <span>{t("set.liveTrayIcon")}</span>
          <button
            className={`toggle ${s.trayLiveIcon ? "on" : ""}`}
            aria-label={t("set.liveTrayIcon")}
            onClick={() => patch({ trayLiveIcon: !s.trayLiveIcon })}
          />
        </div>
        <div className="row">
          <span>{t("set.floatingHud")}</span>
          <button
            className={`toggle ${s.hudEnabled ? "on" : ""}`}
            aria-label={t("set.floatingHud")}
            onClick={premiumOnly(s.hudEnabled, () => patch({ hudEnabled: !s.hudEnabled }))}
          />
        </div>
        <div className="row">
          <span>{t("set.desktopLyrics")}</span>
          <button
            className={`toggle ${s.deskLyricsEnabled ? "on" : ""}`}
            aria-label={t("set.desktopLyrics")}
            onClick={premiumOnly(s.deskLyricsEnabled, () => patch({ deskLyricsEnabled: !s.deskLyricsEnabled }))}
          />
        </div>

        <div className="row">
          <span>{t("set.language")}</span>
          <select
            value={s.language}
            onChange={(e) => patch({ language: e.target.value })}
          >
            {(Object.keys(LANG_NAMES) as Array<keyof typeof LANG_NAMES>).map((l) => (
              <option key={l} value={l}>{LANG_NAMES[l]}</option>
            ))}
          </select>
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="license">
          <span className="setghead">
            <Key />
            {t("set.grp.license")}
          </span>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.license")}</span>
          <span className="license-note">{t("prem.copy")}</span>
          {license.state === "valid" && (
            <span className="license-ok">
              {t("set.licensed")}{license.customer_email ? ` ${license.customer_email}` : ""}
            </span>
          )}
          {license.state === "offline" && <span className="license-ok">{t("set.licensedOffline")}</span>}
          {license.state === "invalid" && <span className="license-bad">{license.reason}</span>}
          {license.state !== "valid" && license.state !== "offline" && (
            <>
              <input
                type="text" placeholder={t("set.licenseKey")} value={key}
                onChange={(e) => setKey(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && activate()}
              />
              <div className="seg">
                <button disabled={!key.trim() || activating} onClick={activate}>
                  {activating ? t("set.activating") : t("set.activate")}
                </button>
                <button
                  disabled={!checkout}
                  title={checkout ? undefined : t("prem.salesUnavailable")}
                  onClick={() => checkout && void bridge.openUrl(checkout)}
                >
                  {t("set.buyLicense")}
                </button>
              </div>
            </>
          )}
          {(license.state === "valid" || license.state === "offline") && (
            <div className="seg">
              <button onClick={() => bridge.deactivateLicense().then((lic) => {
                setLicense(lic);
                setLicenseState(lic);
              })}>
                {t("set.deactivate")}
              </button>
            </div>
          )}
        </div>
        </div>
        </section>

        <section className="setblock" data-setgrp="about">
          <span className="setghead">
            <Info />
            {t("set.grp.about")}
          </span>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.aboutTitle")}</span>
          <span className="license-note">{t("set.aboutBody")}</span>
          <div className="seg">
            <button onClick={() => bridge.openUrl("https://github.com/tatitoxt/aurora")}>GitHub</button>
            <button onClick={() => bridge.openUrl("https://github.com/tatitoxt/aurora/issues")}>Support</button>
          </div>
        </div>
        </div>
        </section>
        </div>
      </div>
    </div>
  );
}
