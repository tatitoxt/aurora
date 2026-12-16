import { Fragment } from "react";
import { useT } from "../../i18n";
import { Art, EmptyState } from "./bits";
import type { View } from "./types";
import { ClockCounterClockwise, Play } from "@phosphor-icons/react";
import type { PlayRecord } from "../../bridge";

/** Recently played grid, grouped by day (Today / Yesterday / date). */
export default function RecentView({
  empty,
  recGroups,
  playRecent,
  recArt,
  go,
}: {
  empty: boolean;
  recGroups: { label: string; rows: PlayRecord[] }[];
  playRecent: (r: PlayRecord) => void;
  recArt: (r: PlayRecord) => string | undefined;
  go: (v: View) => void;
}) {
  const t = useT();
  return (
<section className="brw__section">
  {empty && (
    <EmptyState
      icon={<ClockCounterClockwise size={22} />}
      title={t("brw.emptyRecentTitle")}
      hint={t("brw.noTracks")}
      action={t("brw.emptyCta")}
      onAction={() => go("search")}
    />
  )}
  {recGroups.map((g) => (
    <Fragment key={g.label}>
      {recGroups.length > 1 && (
        <span className="brw__kick brw__qsection">{g.label}</span>
      )}
      <div className="brw__grid">
        {g.rows.map((r) => (
          <button
            key={`${r.trackId}-${r.playedAtMs}`}
            className="brw__card"
            title={`${r.title} — ${r.artist}`}
            onClick={() => playRecent(r)}
          >
            <Art url={recArt(r)} />
            <span className="brw__cardplay" aria-hidden>
              <Play weight="fill" />
            </span>
            <span className="brw__cardt">{r.title}</span>
            <span className="brw__cards">{r.artist}</span>
          </button>
        ))}
      </div>
    </Fragment>
  ))}
</section>
);
}
