import { useEffect, useState } from "react";
import { useLocation } from "react-router-dom";
import { ArrowUpRight, Browser, DownloadSimple, FolderOpen, X } from "@phosphor-icons/react";
import { bridge } from "./bridge";
import { useT } from "./i18n";

const KEY = "noctbeat.onboarded.v1";

/** First-run bridge setup. Browsers intentionally require the user to load or
 * confirm the extension; this makes that step explicit instead of pretending
 * a silent install is possible. */
export default function OnboardingGate() {
  const t = useT();
  const loc = useLocation();
  const native = bridge.isTauri();
  const [open, setOpen] = useState(() => {
    try {
      return !localStorage.getItem(KEY);
    } catch {
      return false;
    }
  });
  const [ext, setExt] = useState<Awaited<ReturnType<typeof bridge.getExtStatus>>>(null);
  const hiddenRoute = loc.pathname === "/hud" || loc.pathname === "/desklyrics";
  const close = () => {
    try {
      localStorage.setItem(KEY, "1");
    } catch {
      /* private mode: close for this run */
    }
    setOpen(false);
  };
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);
  useEffect(() => {
    if (!open) return;
    let live = true;
    const poll = () => {
      void bridge
        .getExtStatus()
        .then((status) => {
          if (live) setExt(status);
        })
        .catch(() => {
          if (live) setExt(null);
        });
    };
    poll();
    const id = window.setInterval(poll, 2000);
    return () => {
      live = false;
      window.clearInterval(id);
    };
  }, [open]);
  if (!open || hiddenRoute) return null;
  return (
    <div className="onb" role="presentation">
      <div className="onb__card" role="dialog" aria-modal="true" aria-labelledby="onb-title">
        <button className="onb__close" aria-label={t("brw.cancel")} title={t("brw.cancel")} onClick={close}>
          <X size={15} />
        </button>
        <span className="onb__kicker">{t("onb.kicker")}</span>
        <h2 id="onb-title">{t("onb.title")}</h2>
        <ol className="onb__steps">
          <li>
            <strong>{t("onb.step1")}</strong>
            <p>{t("onb.step1Body")}</p>
          </li>
          <li>
            <strong>{t("onb.step2")}</strong>
            <p>{t("onb.step2Body")}</p>
          </li>
          <li>
            <strong>{t("onb.step3")}</strong>
            <p>{t("onb.step3Body")}</p>
          </li>
        </ol>
        <div className={`onb__status${ext?.tabs ? " is-connected" : ""}`} aria-live="polite">
          <span className="onb__statusdot" />
          <span>{ext?.tabs ? t("onb.connected") : t("onb.waiting")}</span>
          {ext?.provider && <code>{ext.provider}</code>}
        </div>
        <div className="onb__actions">
          {native ? (
            <>
              <button
                className="onb__primary"
                title={t("onb.chromiumHelp")}
                onClick={() => void bridge.openExtensionFolder("chromium").catch(() => {})}
              >
                <FolderOpen size={15} />{t("onb.chromiumAction")}
              </button>
              <button
                className="onb__secondary"
                title={t("onb.firefoxHelp")}
                onClick={() => void bridge.openExtensionFolder("firefox").catch(() => {})}
              >
                <FolderOpen size={15} />{t("onb.firefoxAction")}
              </button>
            </>
          ) : (
            <>
              <a className="onb__primary" href="noctbeat-bridge-chromium.zip" download title={t("onb.chromiumHelp")}>
                <DownloadSimple size={15} />{t("onb.chromiumAction")}
              </a>
              <a className="onb__secondary" href="noctbeat-bridge-firefox.zip" download title={t("onb.firefoxHelp")}>
                <DownloadSimple size={15} />{t("onb.firefoxAction")}
              </a>
            </>
          )}
          <button
            className="onb__secondary"
            title={t("onb.step2Body")}
            onClick={() => void bridge.openUrl("https://music.youtube.com")}
          >
            <ArrowUpRight size={15} />{t("onb.openMusic")}
          </button>
          <button className="onb__done" title={t("onb.done")} onClick={close}>{t("onb.done")}</button>
        </div>
        <div className="onb__browserhelp">
          <span><Browser size={15} />{t("onb.chromiumHelp")}</span>
          <span><Browser size={15} />{t("onb.firefoxHelp")}</span>
        </div>
      </div>
    </div>
  );
}
