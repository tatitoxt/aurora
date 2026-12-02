import { LockSimple, Sparkle } from "@phosphor-icons/react";
import { useNavigate } from "react-router-dom";
import { bridge } from "./bridge";
import { branding } from "./branding";
import { useT } from "./i18n";

export function premiumCheckoutUrl(config: { checkoutUrl: string; licenseProductId: number }) {
  if (config.licenseProductId <= 0) return null;
  try {
    const url = new URL(config.checkoutUrl);
    if (
      url.protocol !== "https:" ||
      url.hostname !== "noctbeat.lemonsqueezy.com" ||
      !/^\/checkout\/buy\/[A-Za-z0-9_-]+$/.test(url.pathname) ||
      url.pathname.includes("REPLACE_WITH_PRODUCT_ID")
    ) {
      return null;
    }
    return url.toString();
  } catch {
    return null;
  }
}

/** Paywall card shown where a premium-only surface would normally render.
 * Kept small and quiet: the free player remains usable around it. */
export default function PremiumLock({
  compact = false,
  className = "",
}: {
  compact?: boolean;
  className?: string;
}) {
  const t = useT();
  const nav = useNavigate();
  const checkout = premiumCheckoutUrl(branding);
  return (
    <div className={`premlock ${compact ? "premlock--compact" : ""} ${className}`}>
      <div className="premlock__icon" aria-hidden="true">
        <LockSimple size={compact ? 16 : 20} weight="fill" />
      </div>
      <div className="premlock__copy">
        <b>
          <Sparkle size={14} weight="fill" /> {t("prem.title")}
        </b>
        <span>{t("prem.copy")}</span>
      </div>
      <div className="premlock__actions">
        <button
          className="premlock__buy"
          disabled={!checkout}
          title={checkout ? undefined : t("prem.salesUnavailable")}
          onClick={() => {
            if (checkout) void bridge.openUrl(checkout);
          }}
        >
          {checkout ? t("prem.upgrade") : t("prem.salesUnavailable")}
        </button>
        {!compact && (
          <button className="premlock__key" onClick={() => nav("/settings")}>
            {t("prem.enterKey")}
          </button>
        )}
      </div>
    </div>
  );
}
