import { useEffect, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router-dom";
import {
  AppWindow,
  ClockCounterClockwise,
  EyeSlash,
  FileText,
  GearSix,
  Image as ImageIcon,
  Info,
  Key,
  PlayCircle,
  PlugsConnected,
  TextT,
  Users,
  Waveform,
} from "@phosphor-icons/react";
import { branding } from "../branding";
import { isLinux } from "../lib";
import { LANG_NAMES, useT, type MsgKey } from "../i18n";
import { normalizePath, unhide, useHidden } from "../hidden";
import { LYRIC_ANIMS } from "../lyricanim";
import {
  bridge,
  subscribe,
  DEFAULT_SETTINGS,
  EQ_FREQS,
  EQ_PRESETS,
  type LicenseState,
  type ListenStatus,
  type Settings,
  type SettingsPatch,
  type StorageEntry,
} from "../bridge";
import { useNowPlayingMeta } from "../useNowPlayingMeta";
import BrowserSources from "../BrowserSources";
import { setLicenseState, usePremiumStatus } from "../premium";
import { premiumCheckoutUrl } from "../PremiumLock";

function fmtBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let v = bytes / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v >= 100 ? Math.round(v) : v.toFixed(1)} ${units[u]}`;
}

const STO_ICONS: Record<string, ReactNode> = {
  history: <ClockCounterClockwise size={15} />,
  lyrics: <FileText size={15} />,
  artwork: <ImageIcon size={15} />,
  settings: <GearSix size={15} />,
};

function formatListenCode(code: string) {
  return code.length > 4 ? `${code.slice(0, 4)}-${code.slice(4)}` : code;
}

function listenConnectionKey(connection: ListenStatus["connection"]): MsgKey | null {
  if (connection === "connected") return "set.listenStateConnected";
  if (connection === "reconnecting") return "set.listenStateReconnecting";
  if (connection === "lost") return "set.listenStateLost";
  return null;
}

function listenDotClass(connection: ListenStatus["connection"]) {
  if (connection === "reconnecting") return "srcdot srcdot--warn";
  if (connection === "lost") return "srcdot srcdot--lost";
  return "srcdot";
}

/** Remove bearer material before a support snapshot leaves the machine. */
function redactSessionSecrets(text: string | null) {
  if (!text) return null;
  return text
    .replace(/https?:\/\/\S+/gi, "<redacted-url>")
    .replace(/\b[A-Z2-9]{4}-?[A-Z2-9]{4}\b/g, "<redacted-code>")
    .replace(/\b[a-f0-9]{16}\b/gi, "<redacted-token>");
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

/** Whether an emitted full settings object contains every value from one
 * queued patch. Comparing only patched keys keeps machine-owned fields from
 * breaking echo detection when they change independently. */
function matchesSettingsPatch(patch: SettingsPatch, inc: Settings): boolean {
  return Object.entries(patch).every(([key, value]) => {
    const settingKey = key as keyof Settings;
    return JSON.stringify(inc[settingKey]) === JSON.stringify(value);
  });
}

export default function Settings() {
  const t = useT();
  const premium = usePremiumStatus();
  const checkout = premiumCheckoutUrl(branding);
  const [s, setS] = useState<Settings>(DEFAULT_SETTINGS);
  const [outputs, setOutputs] = useState<string[]>([]);
  const [license, setLicense] = useState<LicenseState>({ state: "unlicensed" });
  const [key, setKey] = useState("");
  const [keyErr, setKeyErr] = useState("");
  const [activating, setActivating] = useState(false);
  const activate = () => {
    if (activating) return;
    if (!key.trim()) {
      setKeyErr(t("prem.enterKey"));
      return;
    }
    setKeyErr("");
    setActivating(true);
    bridge.activateLicense(key.trim())
      .then((lic) => {
        setLicense(lic);
        setLicenseState(lic);
      })
      .finally(() => setActivating(false));
  };
  const [loaded, setLoaded] = useState(false);
  const np = useNowPlayingMeta();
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
    void bridge.listenStatus().then(setLst).catch(() => {});
    return subscribe<ListenStatus>("listen", setLst);
  }, []);

  const joinSession = () => {
    const addr = joinAddr.trim();
    if (!addr) return;
    setJoinErr("");
    bridge.listenJoin(addr).then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)));
  };
  const connectionKey = lst ? listenConnectionKey(lst.connection) : null;
  const listenHostName = () => s.listenName?.trim() || undefined;
  const listenPeerSummary = lst?.peerNames.length
    ? `${lst.peerNames.slice(0, 6).join(", ")}${lst.peerNames.length > 6 ? ` +${lst.peerNames.length - 6}` : ""}`
    : null;

  const [backupNote, setBackupNote] = useState("");
  const exportBackup = () => {
    setBackupNote("");
    void bridge.pickSettingsExport()
      .then((path) => (path ? bridge.exportSettings(path).then(() => path) : null))
      .then((path) => {
        if (path) setBackupNote(t("set.backupDone"));
      })
      .catch(() => setBackupNote(t("set.backupFailed")));
  };
  const importBackup = () => {
    setBackupNote("");
    void bridge.pickSettingsImport()
      .then((path) => (path ? bridge.importSettings(path).then(() => path) : null))
      .then((path) => {
        if (path) setBackupNote(t("set.backupDone"));
      })
      .catch(() => setBackupNote(t("set.backupFailed")));
  };

  const [diagNote, setDiagNote] = useState("");
  const [diagJson, setDiagJson] = useState<string | null>(null);
  const [storage, setStorage] = useState<StorageEntry[]>([]);
  const [storageNote, setStorageNote] = useState("");
  const hidden = useHidden();
  const [hiddenTitles, setHiddenTitles] = useState<Map<string, string>>(new Map());
  useEffect(() => {
    if (hidden.size === 0) return;
    let live = true;
    void bridge
      .libraryTracks()
      .then((items) => {
        if (!live) return;
        setHiddenTitles(
          new Map(items.map((it) => [normalizePath(it.path), it.track.title])),
        );
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [hidden.size]);
  useEffect(() => {
    let live = true;
    void bridge
      .storageInfo()
      .then((rows) => {
        if (live) setStorage(rows);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);
  const clearStorageRow = (key: string) => {
    void bridge
      .clearStorage(key)
      .then(() => bridge.storageInfo())
      .then((rows) => {
        setStorage(rows);
        setStorageNote(t("set.stoCleared"));
      })
      .catch(() => setStorageNote(t("set.backupFailed")));
  };
  const copyDiagnostics = () => {
    setDiagNote("");
    if (diagJson) {
      void copyText(diagJson).then((ok) => {
        if (ok) setDiagJson(null);
        setDiagNote(t(ok ? "share.copied" : "share.copyUnavailable"));
      });
      return;
    }
    void Promise.all([
      bridge.getSettings(),
      bridge.getLicenseState(),
      bridge.getExtStatus().catch(() => null),
      bridge.getQueue().catch(() => ({ items: [], currentIndex: null })),
      bridge.getNowPlaying().catch(() => null),
    ])
      .then(([st, lic, ext, queue, playing]) => {
        const {
          licenseKey: _licenseKey,
          hudPosition: _hudPosition,
          deskLyricsPosition: _deskLyricsPosition,
          sleepTimerEndsMs: _sleepTimerEndsMs,
          sleepEndOfTrack: _sleepEndOfTrack,
          listenName: _listenName,
          musicDir,
          ...portable
        } = st;
        const diagnostics = {
          generatedAt: new Date().toISOString(),
          app: {
            name: branding.productName,
            version: branding.version,
            platform: navigator.platform,
            tauri: bridge.isTauri(),
            language: st.language,
          },
          settings: {
            ...portable,
            musicDir: musicDir ? "<set>" : null,
          },
          license: {
            state: lic.state,
            reason: lic.state === "invalid" ? lic.reason : undefined,
          },
          bridge: ext && ext.tabs > 0
            ? { connected: true, tabs: ext.tabs, providers: ext.providers ?? (ext.provider ? [ext.provider] : []) }
            : { connected: false, tabs: 0, providers: [] },
          playback: {
            status: playing?.status ?? "unknown",
            positionMs: playing?.positionMs ?? null,
            queueLength: queue.items.length,
            currentIndex: queue.currentIndex,
            track: playing?.track
              ? {
                  title: playing.track.title,
                  artist: playing.track.artist,
                  durationMs: playing.track.durationMs,
                }
              : null,
          },
          listen: {
            hosting: lst?.hosting ?? false,
            following: Boolean(lst?.following),
            peers: lst?.peers ?? 0,
            lastError: redactSessionSecrets(lst?.lastError ?? null),
          },
        };
        setDiagJson(JSON.stringify(diagnostics, null, 2));
        setDiagNote(t("set.diagnosticsReady"));
      })
      .catch(() => setDiagNote(t("share.copyUnavailable")));
  };

  useEffect(() => subscribe<LicenseState>("license", (lic) => setLicense(lic)), []);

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
  // form's copy current so controls reflect the latest values. Each
  // patch echoes a `settings` event back, so echoes of our own
  // saves are skipped: an older save's echo arriving mid-typing would
  // revert newer characters.
  const ownPatches = useRef<SettingsPatch[]>([]);
  useEffect(
    () =>
      subscribe<Settings>("settings", (inc) => {
        const i = ownPatches.current.findIndex((p) => matchesSettingsPatch(p, inc));
        if (i >= 0) {
          /* Writes are ordered. A match for patch N means every earlier patch
             was either written before it or coalesced into this same echo;
             later patches whose values are already visible in the echo were
             coalesced into it too. */
          ownPatches.current.splice(0, i + 1);
          while (
            ownPatches.current.length > 0 &&
            matchesSettingsPatch(ownPatches.current[0], inc)
          ) {
            ownPatches.current.shift();
          }
        }
        /* Apply external changes from the echo, but keep keys with an older
           in-flight patch at their local value so a stale echo cannot move
           the user's cursor/text backwards before the newer echo arrives. */
        setS((current) => {
          if (ownPatches.current.length === 0) return inc;
          const next = { ...inc };
          const out = next as unknown as Record<string, unknown>;
          const local = current as unknown as Record<string, unknown>;
          for (const pending of ownPatches.current) {
            for (const key of Object.keys(pending)) out[key] = local[key];
          }
          return next;
        });
      }),
    [],
  );

  const patch = (p: SettingsPatch) => {
    const next = { ...s, ...p };
    setS(next);
    ownPatches.current.push(p);
    if (ownPatches.current.length > 20) ownPatches.current.shift();
    void bridge.patchSettings(p).catch(() => {
      const i = ownPatches.current.indexOf(p);
      if (i >= 0) ownPatches.current.splice(i, 1);
    });
  };

  if (!loaded) return <div className="glass" />;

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
            <h1 className="pagehead__name">{t("set.title")}</h1>
            <span className="pagehead__links">
              <Link to="/" className="pagehead__link">
                {t("nav.back")}
              </Link>
            </span>
          </div>
        </div>

        <div className="settings__content">
        <section className="setblock" data-setgrp="lyrics">
          <h2 className="setghead">
            <TextT />
            {t("set.grp.lyrics")}
          </h2>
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

        <section className="setblock" data-setgrp="sound">
          <h2 className="setghead">
            <Waveform />
            {t("set.grp.sound")}
          </h2>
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
            {t("set.crossfade")} · {s.crossfadeMs > 0 ? `${(s.crossfadeMs / 1000).toFixed(1)}s` : t("set.off")}
          </span>
          <input
            type="range" min={0} max={12000} step={500} value={s.crossfadeMs}
            onChange={(e) => patch({ crossfadeMs: +e.target.value })}
          />
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="play">
          <h2 className="setghead">
            <PlayCircle />
            {t("set.grp.play")}
          </h2>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.sleepTimer")}</span>
          <select
            value={s.sleepEndOfTrack ? "eot" : s.sleepTimerEndsMs === null ? "" : "armed"}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "armed") return;
              if (v === "eot") {
                void bridge.setSleepEndOfTrack(true);
              } else {
                void bridge.setSleepTimer(v === "" ? null : Number(v));
              }
            }}
          >
            <option value="">{t("set.off")}</option>
            {s.sleepTimerEndsMs !== null && !s.sleepEndOfTrack && (
              <option value="armed">{t("set.armed")}</option>
            )}
            <option value="15">{t("set.minutes15")}</option>
            <option value="30">{t("set.minutes30")}</option>
            <option value="45">{t("set.minutes45")}</option>
            <option value="60">{t("set.minutes60")}</option>
            <option value="90">{t("set.minutes90")}</option>
            <option value="eot">{t("set.endOfTrack")}</option>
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
        <div className="row">
          <span>{t("set.privateSession")}</span>
          <button
            className={`toggle ${s.privateSession ? "on" : ""}`}
            aria-label={t("set.privateSession")}
            title={t("set.privateSessionHint")}
            onClick={() => patch({ privateSession: !s.privateSession })}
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


        </div>
        </section>

        <section className="setblock" data-setgrp="connections">
          <h2 className="setghead">
            <PlugsConnected />
            {t("set.grp.connections")}
          </h2>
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
          <BrowserSources compact />
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="listen">
          <h2 className="setghead">
            <Users />
            {t("set.listen")}
          </h2>
        <div className="setgroup">
        <div className="field">
          {lst?.hosting ? (
            <>
              <span className="share__note">
                <span className={listenDotClass(lst.connection)} /> {t("set.listenHosting")}
                {lst.hostName ? ` · ${lst.hostName}` : ""}
                {lst.peers > 0 ? ` · ${lst.peers} ${t("set.listenPeers")}` : ""}
                {connectionKey ? ` · ${t(connectionKey)}` : ""}
              </span>
              {listenPeerSummary && (
                <span className="share__note" title={lst.peerNames.join(", ")}>
                  {t("set.listenPeerNames")}: {listenPeerSummary}
                </span>
              )}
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
              <div className="seg seg--actions">
                <button onClick={() => bridge.listenHostStop().then(setLst)}>
                  {t("set.listenStop")}
                </button>
              </div>
            </>
          ) : lst?.following ? (
            <>
              <span className="share__note">
                <span className={listenDotClass(lst.connection)} /> {t("set.listenFollowing")}
                {lst.hostName ? ` ${lst.hostName}` : ""} · {lst.following}
                {connectionKey ? ` · ${t(connectionKey)}` : ""}
              </span>
              {listenPeerSummary && (
                <span className="share__note" title={lst.peerNames.join(", ")}>
                  {t("set.listenPeerNames")}: {listenPeerSummary}
                </span>
              )}
              {lst.missingTrack && (
                <span className="share__note">
                  {t("set.listenMissing")}: {lst.missingTrack}
                </span>
              )}
              {lst.lastError && <span className="share__note">{lst.lastError}</span>}
              <div className="seg seg--actions">
                <button onClick={() => bridge.listenLeave().then(setLst)}>
                  {t("set.listenLeave")}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="field">
                <span>{t("set.listenName")}</span>
                <input
                  type="text"
                  aria-label={t("set.listenName")}
                  maxLength={32}
                  placeholder={t("set.listenNamePh")}
                  value={s.listenName ?? ""}
                  onChange={(e) => patch({ listenName: e.target.value || null })}
                />
              </div>
              <div className="listen__row">
                <input
                  type="text"
                  placeholder={t("set.listenAddrPh")}
                  value={joinAddr}
                  onChange={(e) => setJoinAddr(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && joinSession()}
                />
                <div className="seg seg--actions">
                  <button disabled={!joinAddr.trim()} onClick={joinSession}>
                    {t("set.listenJoin")}
                  </button>
                  <button onClick={() => bridge.listenHostStart(listenHostName()).then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)))}>
                    {t("set.listenHost")}
                  </button>
                  <button onClick={() => bridge.listenHostStart(listenHostName(), true).then(setLst).catch((e) => setJoinErr(String(e?.message ?? e)))}>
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
          <h2 className="setghead">
            <AppWindow />
            {t("set.grp.app")}
          </h2>
        <div className="setgroup">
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
        <div className="field">
          <span>{t("set.backup")}</span>
          <span className="license-note">{t("set.backupNote")}</span>
          <div className="seg seg--actions">
            <button onClick={exportBackup}>{t("set.export")}</button>
            <button onClick={importBackup}>{t("set.import")}</button>
          </div>
          {backupNote && <span className="share__note" role="status">{backupNote}</span>}
        </div>
        <div className="field">
          <span>{t("set.diagnostics")}</span>
          <span className="license-note">{t("set.diagnosticsNote")}</span>
          <div className="seg seg--actions">
            <button onClick={copyDiagnostics}>{t("set.copyDiagnostics")}</button>
          </div>
          {diagNote && <span className="share__note" role="status">{diagNote}</span>}
        </div>
        <div className="field">
          <span>{t("set.storage")}</span>
          <span className="license-note">{t("set.storageNote")}</span>
          <div className="stolist">
            {storage.map((row) => (
              <div className="stolist__row" key={row.key}>
                <span className="stolist__icon">{STO_ICONS[row.key] ?? <GearSix size={15} />}</span>
                <span className="stolist__text">
                  <span className="stolist__label">{t(`set.sto.${row.key}` as MsgKey)}</span>
                  <span className="stolist__meta">
                    {fmtBytes(row.bytes)}
                    {row.files > 1 ? ` · ${t("set.stoFiles", { n: row.files })}` : ""}
                  </span>
                </span>
                {row.clearable && (
                  <button className="gbtn gbtn--danger" onClick={() => clearStorageRow(row.key)}>
                    {t("set.stoClear")}
                  </button>
                )}
              </div>
            ))}
          </div>
          {storageNote && <span className="share__note" role="status">{storageNote}</span>}
        </div>
        <div className="field">
          <span>{t("set.hidden")}</span>
          <span className="license-note">{t("set.hiddenNote")}</span>
          {hidden.size === 0 && (
            <div className="stolist stolist--empty">
              <span className="stolist__empty">{t("set.hiddenEmpty")}</span>
            </div>
          )}
          {hidden.size > 0 && (
            <div className="stolist">
              {[...hidden].map((path) => {
                const base = path.split(/[\\/]/).pop() ?? path;
                const dir = path.length > base.length ? path.slice(0, path.length - base.length - 1) : "";
                return (
                  <div className="stolist__row" key={path}>
                    <span className="stolist__icon"><EyeSlash size={15} /></span>
                    <span className="stolist__text">
                      <span className="stolist__label">
                        {hiddenTitles.get(path) ?? base}
                      </span>
                      {dir && <span className="stolist__meta">{dir}</span>}
                    </span>
                    <button className="gbtn" onClick={() => unhide(path)}>{t("set.unhide")}</button>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        </div>
        </section>

        <section className="setblock" data-setgrp="license">
          <h2 className="setghead">
            <Key />
            {t("set.grp.license")}
          </h2>
        <div className="setgroup">
        <div className="field">
          <span className="license-note">{t("prem.copy")}</span>
          <span className="license-note">{t("prem.recovery")}</span>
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
                aria-invalid={keyErr ? "true" : undefined}
                onChange={(e) => {
                  setKey(e.target.value);
                  setKeyErr("");
                }}
                onKeyDown={(e) => e.key === "Enter" && activate()}
              />
              {keyErr && <span className="license-bad" role="alert">{keyErr}</span>}
              <div className="seg seg--actions">
                <button disabled={activating} onClick={activate}>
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
            <div className="seg seg--actions">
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
          <h2 className="setghead">
            <Info />
            {t("set.grp.about")}
          </h2>
        <div className="setgroup">
        <div className="field">
          <span>{t("set.aboutTitle")}</span>
          <span className="license-note">{t("set.aboutBody")}</span>
        </div>
        </div>
        </section>
        </div>
      </div>
    </div>
  );
}
