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

/* Strict alternation, seed artist first: every prefix of the result —
   including the trimmed 40-track mix — keeps the seed at least level
   with all filler combined. The tracks inside each side are already
   shuffled, so the alternation pattern itself is inaudible. */
function weave<T>(a: T[], b: T[]): T[] {
  const out: T[] = [];
  for (let k = 0; k < a.length || k < b.length; k++) {
    if (k < a.length) out.push(a[k]);
    if (k < b.length) out.push(b[k]);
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
    /* Index-walked round-robin that stops as soon as the mix has all
       the filler it can use — at most one per seed track, and never
       more than the 40-track mix length. shift()-walking every pool to
       exhaustion was quadratic on large uneven libraries. */
    const rest: QueueItem[] = [];
    {
      const pools = shuffled([...fillerPools.values()], rand);
      const pos = pools.map(() => 0);
      const need = Math.min(own.length, 40);
      let added = true;
      while (added && rest.length < need) {
        added = false;
        for (let p = 0; p < pools.length && rest.length < need; p++) {
          if (pos[p] < pools[p].length) {
            rest.push(pools[p][pos[p]++]);
            added = true;
          }
        }
      }
    }
    /* Filler never outnumbers the seed's own tracks: the mix is named
       after that artist, so they must not become a minority in it — and
       a huge library can't drown them out either. */
    const filler = rest;
    const tracks = weave(own, filler).slice(0, 40);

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
