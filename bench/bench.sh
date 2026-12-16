#!/usr/bin/env bash
# Rough resource snapshot of a running noctbeat instance.
# Usage: NOCTBEAT_DEMO=1 ./target/debug/noctbeat & sleep 5 && bench/bench.sh
#
# Reports per-process-tree PSS (proportional set size — shared libraries
# divided between the processes sharing them), which is the honest RAM
# figure. Summing RSS instead would double-count WebKit/GTK shared libs.
set -euo pipefail
python3 - <<'PYEOF'
import subprocess, sys
out = subprocess.run(["ps", "-eo", "pid,ppid,comm"], capture_output=True, text=True).stdout
rows = []
for line in out.splitlines()[1:]:
    parts = line.split(None, 2)
    if len(parts) < 3:
        continue
    rows.append((int(parts[0]), int(parts[1]), parts[2]))
roots = [r for r in rows if r[2] == "noctbeat"]
if not roots:
    print("no noctbeat process")
    sys.exit(1)
tree = set(r[0] for r in roots)
changed = True
while changed:
    changed = False
    for r in rows:
        if r[1] in tree and r[0] not in tree:
            tree.add(r[0])
            changed = True
total = 0
per = []
for pid in sorted(tree):
    try:
        txt = open(f"/proc/{pid}/smaps_rollup").read()
    except Exception:
        continue
    pss = rss = 0
    for line in txt.splitlines():
        if line.startswith("Pss:"):
            pss = int(line.split()[1])
        elif line.startswith("Rss:"):
            rss = int(line.split()[1])
    name = next((r[2] for r in rows if r[0] == pid), "?")
    per.append((name, pss, rss))
    total += pss
for name, pss, rss in sorted(per, key=lambda x: -x[1]):
    print(f"  {name:<20} pss {pss/1024:6.0f} MB   rss {rss/1024:6.0f} MB")
print(f"TOTAL PSS (real RAM): {total/1024:.0f} MB across {len(per)} processes")
PYEOF
