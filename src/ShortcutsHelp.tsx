import { useEffect, useState } from "react";
import { X } from "@phosphor-icons/react";
import { useT, type MsgKey } from "./i18n";

type Row = { keys: string; label: MsgKey };
type Group = { title: MsgKey; rows: Row[] };

const GROUPS: Group[] = [
  {
    title: "sc.general",
    rows: [
      { keys: "Ctrl/⌘ K", label: "sc.palette" },
      { keys: "?", label: "sc.help" },
      { keys: "Esc", label: "sc.close" },
      { keys: "Media keys", label: "sc.mediaKeys" },
    ],
  },
  {
    title: "sc.playback",
    rows: [
      { keys: "Space", label: "sc.playPause" },
      { keys: "← / →", label: "sc.seek" },
      { keys: "Shift ← / →", label: "sc.prevNext" },
      { keys: "↑ / ↓", label: "sc.volume" },
      { keys: "S", label: "sc.shuffle" },
      { keys: "R", label: "sc.repeat" },
      { keys: "L", label: "sc.like" },
      { keys: "F", label: "sc.fullscreen" },
    ],
  },
  {
    title: "sc.browse",
    rows: [
      { keys: "/", label: "sc.search" },
      { keys: "Ctrl/⌘ ↑ / ↓", label: "sc.ctrlVolume" },
      { keys: "Ctrl/⌘ ← / →", label: "sc.ctrlTransport" },
      { keys: "Ctrl/⌘ A", label: "sc.selectAll" },
    ],
  },
];

export function ShortcutsTable() {
  const t = useT();
  return (
    <div className="sctable">
      {GROUPS.map((group) => (
        <section className="sctable__group" key={group.title}>
          <h3>{t(group.title)}</h3>
          {group.rows.map((row) => (
            <div className="sctable__row" key={`${group.title}:${row.keys}`}>
              <kbd>{row.keys}</kbd>
              <span>{t(row.label)}</span>
            </div>
          ))}
        </section>
      ))}
    </div>
  );
}

/** Discoverable keyboard help: `?` or Ctrl/Cmd+/ anywhere in the player. */
export default function ShortcutsHelpGate() {
  const t = useT();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const editing = target?.closest("input, textarea, select, [contenteditable]");
      const wantsHelp = e.key === "?" || ((e.ctrlKey || e.metaKey) && e.key === "/");
      if (!open) {
        if (!editing && wantsHelp) {
          e.preventDefault();
          e.stopPropagation();
          setOpen(true);
        }
        return;
      }
      // While the sheet is open it owns the keyboard; playback shortcuts must
      // not fire behind the dialog.
      e.stopPropagation();
      if (e.key === "Escape" || wantsHelp) {
        e.preventDefault();
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [open]);
  if (!open) return null;
  return (
    <div className="schlp" role="presentation" onClick={() => setOpen(false)}>
      <div
        className="schlp__card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="schlp-title"
        onClick={(e) => e.stopPropagation()}
      >
        <button className="schlp__close" aria-label={t("sc.closeSheet")} onClick={() => setOpen(false)}>
          <X size={14} />
        </button>
        <span className="onb__kicker">{t("sc.kicker")}</span>
        <h2 id="schlp-title">{t("sc.title")}</h2>
        <p>{t("sc.body")}</p>
        <ShortcutsTable />
      </div>
    </div>
  );
}
