import type { QueueItem, Stats } from "./bridge";

export type DailyMix = {
  /** Stable identity for the day + seed artist. */
  id: string;
  /** 1-based position, like Spotify's "Daily Mix 1". */
  n: number;
  /** Display-cased artists most present in the mix, seed first. */
  artists: string[];
  tracks: QueueItem[];
};

const UNKNOWN = "unknown artist";
const norm = (s: string) => s.trim().toLowerCase();

/** mulberry32: small deterministic PRNG so a mix is stable within a day. */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let z = Math.imul(a ^ (a >>> 15), 1 | a);
    z = (z + Math.imul(z ^ (z >>> 7), 61 | z)) ^ z;
    return ((z ^ (z >>> 14)) >>> 0) / 4294967296;
  };
}

function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** Local calendar day identity — mixes rotate at midnight local time. */
export function mixDateKey(now = new Date()): string {
  const m = `${now.getMonth() + 1}`.padStart(2, "0");
  const d = `${now.getDate()}`.padStart(2, "0");
  return `${now.getFullYear()}-${m}-${d}`;
}

function shuffled<T>(items: T[], rand: () => number): T[] {
  const out = [...items];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(rand() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}

/* Deterministically weave two lists proportional to their remaining
   lengths, so the seed artist dominates without forming one solid block. */
function weave<T>(a: T[], b: T[], rand: () => number): T[] {
  const out: T[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    const ra = a.length - i;
    const rb = b.length - j;
    if (rb === 0 || (ra > 0 && rand() < ra / (ra + rb))) out.push(a[i++]);
    else out.push(b[j++]);
  }
  return out;
}

/** Spotify-style daily mixes: one per most-listened artist, anchored on
 * that artist's tracks and filled with the rest of the library. The
 * shuffle is seeded by date + artist, so a mix is stable across the day
 * but fresh tomorrow. Untagged files never seed or fill a mix — "Unknown
 * artist" is a missing-tag sentinel, not a real affinity. */
export function buildDailyMixes(
  items: QueueItem[],
  stats: Stats | null,
  key: string,
  count = 4,
): DailyMix[] {
  const artistOf = (it: QueueItem) => norm(it.track.artist);
  const usable = (a: string) => a !== "" && a !== UNKNOWN;
  const byArtist = new Map<string, QueueItem[]>();
  const display = new Map<string, string>();
  for (const it of items) {
    const a = artistOf(it);
    if (!usable(a)) continue;
    if (!display.has(a)) display.set(a, it.track.artist.trim());
    const arr = byArtist.get(a) ?? [];
    arr.push(it);
    byArtist.set(a, arr);
  }
  if (byArtist.size === 0) return [];

  // Seeds: most-played artists first when history exists; otherwise the
  // artists with the most tracks in the library.
  let seeds = (stats?.topArtists ?? [])
    .map((e) => norm(e.name))
    .filter((a) => byArtist.has(a));
  if (seeds.length === 0) {
    seeds = [...byArtist.entries()]
      .sort((x, y) => y[1].length - x[1].length)
      .map(([a]) => a);
  }
  seeds = [...new Set(seeds)].slice(0, count);

  return seeds.map((seed, i) => {
    const rand = rng(hash(`${key}:${seed}`));
    const own = shuffled(byArtist.get(seed) ?? [], rand);
    /* Round-robin across filler artists: a plain shuffle of the library
       lets one large artist dominate the mix, which stops feeling like
       the seed artist's mix at all. */
    const fillerPools = new Map<string, QueueItem[]>();
    for (const it of shuffled(
      items.filter((it) => {
        const a = artistOf(it);
        return a !== seed && usable(a);
      }),
      rand,
    )) {
      const arr = fillerPools.get(artistOf(it)) ?? [];
      arr.push(it);
      fillerPools.set(artistOf(it), arr);
    }
    const rest: QueueItem[] = [];
    {
      const pools = shuffled([...fillerPools.values()], rand);
      let added = true;
      while (added) {
        added = false;
        for (const pool of pools) {
          const next = pool.shift();
          if (next) {
            rest.push(next);
            added = true;
          }
        }
      }
    }
    /* Filler never outnumbers the seed's own tracks: the mix is named
       after that artist, so they must not become a minority in it — and
       a huge library can't drown them out either. */
    const filler = rest.slice(0, own.length);
    const tracks = weave(own, filler, rand).slice(0, 40);

    const freq = new Map<string, number>();
    for (const tr of tracks) {
      const a = artistOf(tr);
      freq.set(a, (freq.get(a) ?? 0) + 1);
    }
    const artists = [seed, ...[...freq.keys()].filter((a) => a !== seed)]
      .sort((x, y) =>
        x === seed ? -1 : y === seed ? 1 : (freq.get(y) ?? 0) - (freq.get(x) ?? 0),
      )
      .slice(0, 3)
      .map((a) => display.get(a) ?? a);

    return { id: `${key}:${seed}`, n: i + 1, artists, tracks };
  });
}
