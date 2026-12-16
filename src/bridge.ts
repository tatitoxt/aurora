// Typed bridge over the Tauri commands (docs/CONTRACT.md). In a plain browser
// (pnpm dev, tests) it serves the same demo playlist as Rust DemoSource.

import { branding } from "./branding";

export interface Track {
  id: string;
  title: string;
  artist: string;
  album: string;
  artworkUrl: string;
  durationMs: number;
}
export type PlaybackStatus = "playing" | "paused" | "stopped";
export interface NowPlaying {
  track: Track | null;
  status: PlaybackStatus;
  positionMs: number;
  /** Source-reported speed multiplier; absent only in older/demo payloads. */
  playbackRate?: number;
  /** False while a browser stream is buffering or seeking; absent in older payloads. */
  progressing?: boolean;
  /** Which source produced this snapshot ("local", "mpris", "demo", ...). */
  source: string;
  updatedAtMs: number;
}
export type Control = "play-pause" | "next" | "previous";
export interface LrcLine {
  atMs: number;
  text: string;
  /** Enhanced-LRC word timestamps when the source provides them. */
  words?: { atMs: number; text: string }[] | null;
}
export interface EnergyUpdate {
  level: number;
  beat: boolean;
  bpm?: number;
  bands: number[];
}
export interface ExtStatus {
  tabs: number;
  provider: string | null;
  providers?: string[];
}
export interface Settings {
  version: number;
  /** Track artwork + beat/progress ring in the tray icon. */
  trayLiveIcon: boolean;
  licenseKey: string | null;
  hudEnabled: boolean;
  hudAlwaysOnTop: boolean;
  hudPosition: [number, number] | null;
  musicDir: string | null;
  theme: ThemeSettings;
  /** "lines" (scrolling list) or "karaoke" (word-by-word). */
  lyricsMode: string;
  /** Stage backdrop plays the official music video when the Bridge knows it. */
  videoBackdrop: boolean;
  /** Animated "liquid" gradient blobs behind player surfaces. */
  ambientBg: boolean;
  /** Stage draws no backdrop: the desktop wallpaper shows through. */
  transparentBg: boolean;
  /** Glass panel opacity 0-100: lower shows more of the desktop through. */
  glassOpacity: number;
  /** Audio output device name; null = OS default. */
  audioOutput: string | null;
  /** Active EQ preset name; "custom" after a slider moves. */
  eqPreset: string;
  /** Per-band gain in dB (5 bands: 60/250/1k/4k/12k Hz). Empty = flat. */
  eqBands: number[];
  /** Master sound effect: "off" | "reverb" | "8d" | "echo". */
  soundFx: string;
  /** UI language code: en, es, pt, fr, de, it, ja, zh, ko. */
  language: string;
  /** Karaoke lyric animation preset. */
  lyricAnim: string;
  /** Crossfade length in ms between tracks; 0 = hard cut. */
  crossfadeMs: number;
  /** Floating karaoke overlay window on the desktop. */
  deskLyricsEnabled: boolean;
  /** Restored overlay position, physical px. */
  deskLyricsPosition: [number, number] | null;
  /** Epoch ms when the sleep timer fires; null = off. */
  sleepTimerEndsMs: number | null;
  /** End-of-track sleep timer: pause when the current local track ends. */
  sleepEndOfTrack: boolean;
  /** Restore the last queue paused at its position on launch. */
  resumeOnLaunch: boolean;
  /** Desktop notification when the track changes. */
  notifyTrackChange: boolean;
  /** Private session: do not write playback to listening history. */
  privateSession: boolean;
  discordRpc: boolean;
  /** Display name friends see when this machine hosts a Listen session. */
  listenName: string | null;
}

/** Preferences a webview may patch directly. Command-owned machine/audio/window
 * state is intentionally excluded so partial saves cannot rewind it. */
export type SettingsPatch = Partial<
  Omit<
    Settings,
    | "version"
    | "licenseKey"
    | "audioOutput"
    | "hudAlwaysOnTop"
    | "hudPosition"
    | "deskLyricsPosition"
    | "sleepTimerEndsMs"
    | "sleepEndOfTrack"
    | "eqPreset"
    | "eqBands"
    | "soundFx"
  >
>;

/** EQ band center frequencies, Hz — mirrors noctbeat_core::eq::EQ_FREQS. */
export const EQ_FREQS = [60, 250, 1000, 4000, 12000];
/** Named EQ presets as dB arrays matching EQ_FREQS. */
export const EQ_PRESETS: Record<string, number[]> = {
  flat: [0, 0, 0, 0, 0],
  bass: [6, 4, 0, 0, 0],
  vocal: [-2, 0, 4, 3, 0],
  treble: [0, 0, 0, 3, 5],
};

export interface ThemeSettings {
  name: string;
  accent: string | null;
  accent2: string | null;
  /** Accents follow the playing track's artwork (manual picks win). */
  dynamic: boolean;
}
/** Catalog search hit: metadata only, played via a provider. */
export interface CatalogSong {
  title: string;
  artist: string;
  album: string;
  durationMs: number;
  artworkUrl: string;
  /** 30s MP3 preview when the source provides one (iTunes does). */
  previewUrl?: string;
  /** Release-level artist credit; track artists often add featured guests. */
  collectionArtist?: string;
  /** Release ordering metadata when the catalog source provides it. */
  discNumber?: number;
  trackNumber?: number;
  /** iTunes collection identity, used to keep same-name editions separate. */
  collectionId?: number;
}
export interface QueueItem {
  track: Track;
  path: string;
}
export interface QueueState {
  items: QueueItem[];
  currentIndex: number | null;
}

export interface ImportResult {
  imported: number;
  remote: number;
  missing: number;
}
export interface ExportResult {
  path: string;
  exported: number;
  skippedRemote: number;
}
export interface PlaylistFile {
  name: string;
  path: string;
}
export interface PlaylistTrack {
  title: string;
  artist: string;
  durationMs: number;
  path: string;
  remote: boolean;
}
export interface PlayRecord {
  trackId: string;
  title: string;
  artist: string;
  /** "local", "mpris", "demo", ... — where playback came from. */
  source: string;
  durationMs: number;
  msListened: number;
  playedAtMs: number;
}
export interface TopEntry {
  name: string;
  /** Track artist; empty for artist entries. */
  sub: string;
  plays: number;
  ms: number;
}
export interface DayStat {
  /** "YYYY-MM-DD". */
  date: string;
  plays: number;
  ms: number;
}
export interface TzOffsetChange {
  atMs: number;
  offsetMinutes: number;
}

export interface StorageEntry {
  key: string;
  bytes: number;
  files: number;
  clearable: boolean;
}

export interface Stats {
  totalMs: number;
  plays: number;
  topTracks: TopEntry[];
  topArtists: TopEntry[];
  /** Daily activity, oldest first. */
  days: DayStat[];
}
export interface ArtistStats {
  artist: string;
  plays: number;
  totalMs: number;
  tracks: TopEntry[];
}

export interface Wrapped {
  /** Calendar month, "YYYY-MM". */
  month: string;
  totalMs: number;
  plays: number;
  uniqueTracks: number;
  uniqueArtists: number;
  streakDays: number;
  bestDay: DayStat | null;
  topTracks: TopEntry[];
  topArtists: TopEntry[];
}
export interface ListenStatus {
  hosting: boolean;
  hostAddr: string | null;
  /** Session token embedded in the share link; web sessions use a short typeable code. */
  hostKey: string | null;
  /** `lan` or `web` while hosting. */
  hostTransport: "lan" | "web" | null;
  hostName: string | null;
  peers: number;
  /** Display names shared by listeners in the active session. */
  peerNames: string[];
  following: string | null;
  missingTrack: string | null;
  /** Health of the active hosted or followed session. */
  connection: "connected" | "reconnecting" | "lost" | null;
  lastError: string | null;
}

export type LicenseState =
  | { state: "unlicensed" }
  | { state: "valid"; customer_email: string | null; last_validated_ms: number }
  | { state: "invalid"; reason: string }
  | { state: "offline"; grace_until_ms: number };

export const DEFAULT_SETTINGS: Settings = {
  version: 1,
  trayLiveIcon: true,
  licenseKey: null,
  hudEnabled: false,
  hudAlwaysOnTop: true,
  hudPosition: null,
  musicDir: null,
  theme: { name: "noct", accent: null, accent2: null, dynamic: true },
  lyricsMode: "lines",
  videoBackdrop: true,
  ambientBg: true,
  transparentBg: false,
  glassOpacity: 68,
  audioOutput: null,
  eqPreset: "flat",
  eqBands: [],
  soundFx: "off",
  language: "en",
  lyricAnim: "fade",
  crossfadeMs: 3000,
  deskLyricsEnabled: false,
  deskLyricsPosition: null,
  sleepTimerEndsMs: null,
  sleepEndOfTrack: false,
  resumeOnLaunch: true,
  notifyTrackChange: true,
  privateSession: false,
  discordRpc: true,
  listenName: null,
};

const isTauri = () =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Resolve an artwork reference (http(s), data:, file://, or a bare absolute
 * path from the local art cache) to a URL an <img> can load. */
export async function artSrc(url: string): Promise<string> {
  if (!url || !isTauri()) return url;
  if (/^(https?|data|blob):/.test(url)) return url;
  const { convertFileSrc } = await import("@tauri-apps/api/core");
  const path = url.startsWith("file://") ? url.slice(7) : url;
  return convertFileSrc(path);
}

async function invokeCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const tauri = (window as any).__TAURI__?.core ?? (window as any).__TAURI_INTERNALS__;
  const { invoke } = await import("@tauri-apps/api/core");
  void tauri;
  return invoke<T>(cmd, args);
}

// Catalog metadata changes slowly compared with how often users edit a search
// or revisit an album. Keep a small per-window TTL cache and, just as
// importantly, share in-flight requests so a trailing debounce cannot issue the
// same iTunes query twice.
const CATALOG_CACHE_TTL_MS = 30 * 60 * 1000;

type CatalogCache<T> = {
  entries: Map<string, { expires: number; value: T }>;
  inflight: Map<string, Promise<T>>;
  limit: number;
};

function catalogCache<T>(limit: number): CatalogCache<T> {
  return { entries: new Map(), inflight: new Map(), limit };
}

const catalogSearchCache = catalogCache<CatalogSong[]>(24);
const catalogCollectionCache = catalogCache<CatalogSong[]>(32);
const catalogVideoCache = catalogCache<string | null>(256);

function catalogKey(value: string): string {
  return value.trim().toLowerCase().replace(/\s+/g, " ");
}

function cachedCatalog<T>(
  cache: CatalogCache<T>,
  key: string,
  load: () => Promise<{ value: T; cacheable: boolean }>,
): Promise<T> {
  const hit = cache.entries.get(key);
  if (hit) {
    if (hit.expires > Date.now()) {
      cache.entries.delete(key);
      cache.entries.set(key, hit);
      return Promise.resolve(hit.value);
    }
    cache.entries.delete(key);
  }
  const pending = cache.inflight.get(key);
  if (pending) return pending;

  const request = load()
    .then(({ value, cacheable }) => {
      if (cacheable) {
        const now = Date.now();
        for (const [entryKey, entry] of cache.entries) {
          if (entry.expires <= now) cache.entries.delete(entryKey);
        }
        if (!cache.entries.has(key) && cache.entries.size >= cache.limit) {
          const oldest = cache.entries.keys().next().value;
          if (oldest !== undefined) cache.entries.delete(oldest);
        }
        cache.entries.set(key, { value, expires: now + CATALOG_CACHE_TTL_MS });
      }
      return value;
    })
    .finally(() => {
      cache.inflight.delete(key);
    });
  cache.inflight.set(key, request);
  return request;
}

function catalogVideoLookup(artist: string, title: string): Promise<string | null> {
  const key = `${catalogKey(artist)}\0${catalogKey(title)}`;
  return cachedCatalog(catalogVideoCache, key, () =>
    invokeCmd<string | null>("catalog_video", { artist, title }).then((value) => ({
      value,
      cacheable: true,
    })),
  );
}

// ---- Browser mock (mirrors crates/noctbeat-core/src/media/demo.rs) ---------

/* Real tracks + their official YouTube videos: the browser preview has no
 * Bridge tab, so the videoclip backdrop plays the real embed (audio included)
 * instead of a stock sample. 6th field = YouTube video id. */
const DEMO_PLAYLIST: Array<[string, string, string, number, string, string]> = [
  ["Lucid Dreams", "Juice WRLD", "Goodbye & Good Riddance", 239_000, "https://i.ytimg.com/vi/mzB1VGEGcSU/mqdefault.jpg", "mzB1VGEGcSU"],
  ["Blinding Lights", "The Weeknd", "After Hours", 200_000, "https://i.ytimg.com/vi/4NRXx6U8ABQ/mqdefault.jpg", "4NRXx6U8ABQ"],
  ["Starboy", "The Weeknd, Daft Punk", "Starboy", 230_000, "https://i.ytimg.com/vi/34Na4j8AVgA/mqdefault.jpg", "34Na4j8AVgA"],
  ["Levitating", "Dua Lipa", "Future Nostalgia", 203_000, "https://i.ytimg.com/vi/TUVcZfQe-Kw/mqdefault.jpg", "TUVcZfQe-Kw"],
  ["bad guy", "Billie Eilish", "When We All Fall Asleep, Where Do We Go?", 194_000, "https://i.ytimg.com/vi/DyDfgMOUjCI/mqdefault.jpg", "DyDfgMOUjCI"],
  ["Sunflower", "Post Malone, Swae Lee", "Spider-Man: Into the Spider-Verse", 158_000, "https://i.ytimg.com/vi/ApXoWvfEYVU/mqdefault.jpg", "ApXoWvfEYVU"],
  ["Circles", "Post Malone", "Hollywood's Bleeding", 215_000, "https://i.ytimg.com/vi/wXhTHyIgQ_U/mqdefault.jpg", "wXhTHyIgQ_U"],
  ["As It Was", "Harry Styles", "Harry's House", 167_000, "https://i.ytimg.com/vi/H5v3kku4y6Q/mqdefault.jpg", "H5v3kku4y6Q"],
  ["Stay", "The Kid LAROI, Justin Bieber", "F*ck Love 3+", 141_000, "https://i.ytimg.com/vi/kTJczUoc26U/mqdefault.jpg", "kTJczUoc26U"],
];

const DEMO_LRC: LrcLine[] = [
  [0, "Lights out, the room goes quiet"],
  [4_000, "Synth lines running through the wires"],
  [8_000, "Every word begins to glow"],
  [12_000, "Colors only night can know"],
  [16_000, "Hold the beat, don't let it die"],
  [20_000, "We glow like embers in the sky"],
].map(([atMs, text]) => ({ atMs: atMs as number, text: text as string }));

class MockSource {
  index = 0;
  playlist: typeof DEMO_PLAYLIST = DEMO_PLAYLIST;
  status: PlaybackStatus = "playing";
  positionMs = 0;
  anchor = Date.now();

  private pos() {
    return this.status === "playing"
      ? this.positionMs + Date.now() - this.anchor
      : this.positionMs;
  }

  private track(): Track | null {
    const entry = this.playlist[this.index % this.playlist.length];
    if (!entry) return null;
    const [title, artist, album, durationMs, artworkUrl] = entry;
    return { id: `${artist} — ${title}`, title, artist, album, artworkUrl, durationMs };
  }

  poll(): NowPlaying {
    if (this.playlist.length === 0) {
      this.status = "stopped";
      return { track: null, status: "stopped", positionMs: 0, source: "demo", updatedAtMs: Date.now() };
    }
    let p = this.pos();
    const t = this.track();
    if (t && p >= t.durationMs) this.skip(1), (p = this.pos());
    return { track: this.track(), status: this.status, positionMs: p, source: "demo", updatedAtMs: Date.now() };
  }

  control(cmd: Control) {
    if (cmd === "play-pause") {
      this.positionMs = this.pos();
      this.anchor = Date.now();
      this.status = this.status === "playing" ? "paused" : "playing";
    } else this.skip(cmd === "next" ? 1 : -1);
  }

  private skip(dir: number) {
    if (this.playlist.length === 0) {
      this.index = 0;
      this.status = "stopped";
      this.positionMs = 0;
      return;
    }
    this.index = (this.index + dir + this.playlist.length) % this.playlist.length;
    this.positionMs = 0;
    this.anchor = Date.now();
  }

  seek(positionMs: number) {
    const dur = this.track()?.durationMs ?? Infinity;
    this.positionMs = Math.max(0, Math.min(positionMs, dur));
    this.anchor = Date.now();
  }
}

const mock = new MockSource();
const listeners = new Map<string, Set<(p: unknown) => void>>();

/* Browser preview playlist store: backs listPlaylists/playlistTracks/…
 * so imports (incl. simulated Spotify URLs) behave like the real app. */
interface MockPlaylistFile {
  file: PlaylistFile;
  tracks: PlaylistTrack[];
}
const demoTracks = (remote: boolean, base: string): PlaylistTrack[] =>
  DEMO_PLAYLIST.map(([title, artist, , durationMs], i) => ({
    title,
    artist,
    durationMs,
    path: `${base}/${i}.mp3`,
    remote,
  }));
const mockPlaylistStore: MockPlaylistFile[] = [
  { file: { name: "Favorites", path: "/demo/favorites.m3u8" }, tracks: demoTracks(false, "/demo") },
];
/* Session-scoped exact backups for Undo in the preview, mirroring
   the desktop command. */
const mockPlaylistBackups = new Map<string, { file: PlaylistFile; tracks: PlaylistTrack[] }>();
const findPl = (path: string) => mockPlaylistStore.find((m) => m.file.path === path);

/* Browser preview volume: the YouTube-embed backdrop listens here so the
 * stage slider actually reaches it (there is no native audio path). */
let previewVolume = 0.8;
const previewVolSubs = new Set<(v: number) => void>();
export function previewVolumeNow(): number {
  return previewVolume;
}
export function onPreviewVolume(cb: (v: number) => void): () => void {
  previewVolSubs.add(cb);
  return () => {
    previewVolSubs.delete(cb);
  };
}
let settingsStore: Settings = { ...DEFAULT_SETTINGS };
/* Tauri may run concurrent invocations out of order. Patches from one
 * webview are serialized, and input received while a write is in flight is
 * coalesced into the next write with latest-value-wins semantics. Rapid
 * sliders therefore stay ordered without turning every pixel into a disk
 * write; disjoint command-owned fields use their own commands. */
let pendingSettingsPatch: SettingsPatch | null = null;
let settingsPatchWaiters: {
  resolve: (value: null) => void;
  reject: (reason?: unknown) => void;
}[] = [];
let settingsPatchFlushing = false;

async function flushSettingsPatches() {
  while (pendingSettingsPatch) {
    const batch = pendingSettingsPatch;
    const waiters = settingsPatchWaiters;
    pendingSettingsPatch = null;
    settingsPatchWaiters = [];
    try {
      await invokeCmd<null>("patch_settings", { patch: batch });
      waiters.forEach((w) => w.resolve(null));
    } catch (error) {
      waiters.forEach((w) => w.reject(error));
    }
  }
  settingsPatchFlushing = false;
}

function queueSettingsPatch(patch: SettingsPatch): Promise<null> {
  return new Promise((resolve, reject) => {
    pendingSettingsPatch = { ...(pendingSettingsPatch ?? {}), ...patch };
    settingsPatchWaiters.push({ resolve, reject });
    if (!settingsPatchFlushing) {
      settingsPatchFlushing = true;
      void flushSettingsPatches();
    }
  });
}

/** OS drag & drop of files/folders onto the window (Tauri webview
 * event). Paths are real filesystem paths. */
export function onFileDrop(cb: (paths: string[]) => void): () => void {
  if (isTauri()) {
    return asyncSubscription(() =>
      import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          if (e.payload.type === "drop") cb(e.payload.paths);
        }),
      ),
    );
  }
  return () => {};
}

/** Register an async event subscription with correct cleanup ordering.
 * Tauri listener registration resolves asynchronously; without this, a
 * component unmounted during registration would leak the listener forever. */
export function asyncSubscription(start: () => Promise<() => void>): () => void {
  let off: (() => void) | undefined;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  const attemptStart = (attempt: number) => {
    void start()
      .then((u) => {
        if (disposed) u();
        else off = u;
      })
      .catch(() => {
        /* Webviews can finish their first render before Tauri's IPC plugin is
           ready. Event registration is fire-and-forget, so without a retry a
           cold-start failure would silently remove live updates forever. */
        if (disposed || attempt + 1 >= 50) return;
        retryTimer = setTimeout(() => attemptStart(attempt + 1), 100);
      });
  };
  attemptStart(0);
  return () => {
    if (disposed) return;
    disposed = true;
    if (retryTimer) clearTimeout(retryTimer);
    off?.();
  };
}

export function subscribe<T>(event: "now-playing" | "energy" | "settings" | "queue" | "listen" | "fullscreen" | "license" | "ext-status" | "volume" | "history" | "library", cb: (p: T) => void): () => void {
  if (isTauri()) {
    return asyncSubscription(() =>
      import("@tauri-apps/api/event").then(({ listen }) =>
        listen<T>(event, (e) => cb(e.payload)),
      ),
    );
  }
  let set = listeners.get(event);
  if (!set) listeners.set(event, (set = new Set()));
  const fn = cb as (p: unknown) => void;
  set.add(fn);
  return () => set!.delete(fn);
}

function emitMock(event: string, payload: unknown) {
  listeners.get(event)?.forEach((cb) => cb(payload));
}

/* The browser demo derives its fake Recently Played list from the demo
   queue, so queue mutations must invalidate both views. Real history is
   backend-owned and is not affected by queue edits. */
function emitMockQueueMutation() {
  emitMock("queue", mockQueueState());
  emitMock("history", true);
}

let mockListen: ListenStatus = {
  hosting: false,
  hostAddr: null,
  hostKey: null,
  hostTransport: null,
  hostName: null,
  peers: 0,
  peerNames: [],
  following: null,
  missingTrack: null,
  connection: null,
  lastError: null,
};

function normalizeListenCode(input: string): string | null {
  const compact = input.replace(/[\s-]/g, "").toUpperCase();
  return compact.length === 8 && /^[ABCDEFGHJKLMNPQRSTUVWXYZ23456789]{8}$/.test(compact)
    ? compact
    : null;
}

let mockTimer: ReturnType<typeof setInterval> | null = null;
function ensureMockLoop() {
  if (isTauri() || mockTimer) return;
  mockTimer = setInterval(() => {
    const np = mock.poll();
    emitMock("now-playing", np);
    const playing = np.status === "playing";
    const beat = playing && np.positionMs % 500 < 200;
    const level = playing ? (beat ? 0.85 : 0.5) : 0;
    // Rotating hump mirroring the backend synthetic spectrum.
    const center = Math.floor(np.positionMs / 400) % 16;
    const bands = Array.from({ length: 16 }, (_, i) => {
      const d = Math.min(Math.abs(i - center), 16 - Math.abs(i - center));
      return Math.min(1, level * Math.max(0.08, 1 - d / 7));
    });
    emitMock("energy", {
      level,
      beat,
      bpm: playing ? 120 : undefined,
      bands,
    } satisfies EnergyUpdate);
  }, 200);
}
ensureMockLoop();

function mockQueueState(): QueueState {
  return {
    items: mock.playlist.map(([title, artist, album, durationMs, artworkUrl], i) => {
      /* Keep the demo path tied to the song, not its queue position —
         reordering the queue must not make drag-to-playlist save a
         different track under the same /demo/N path. */
      const demoIndex = DEMO_PLAYLIST.findIndex(([t, a]) => t === title && a === artist);
      return {
        track: {
          id: `${artist} — ${title}`,
          title,
          artist,
          album,
          artworkUrl,
          durationMs,
        },
        path: `/demo/${demoIndex >= 0 ? demoIndex : i}.mp3`,
      };
    }),
    currentIndex: mock.index,
  };
}

/** Exact local-offset transitions over the last 45 days. Stats need 14 days
 * and a monthly recap at most 31+13 trailing days, so this window covers both;
 * scanning hourly and binary-searching each change preserves DST boundaries. */
function localTzOffsetChanges(): TzOffsetChange[] {
  const hour = 3_600_000;
  const end = Date.now();
  const start = end - 45 * 24 * hour;
  const offsetAt = (ms: number) => -new Date(ms).getTimezoneOffset();
  let offset = offsetAt(start);
  const changes: TzOffsetChange[] = [{ atMs: start, offsetMinutes: offset }];
  for (let t = start + hour; t <= end; t += hour) {
    const next = offsetAt(t);
    if (next === offset) continue;
    let lo = t - hour;
    let hi = t;
    while (hi - lo > 1) {
      const mid = lo + Math.floor((hi - lo) / 2);
      if (offsetAt(mid) === offset) lo = mid;
      else hi = mid;
    }
    changes.push({ atMs: hi, offsetMinutes: next });
    offset = next;
  }
  return changes;
}

export const bridge = {
  artSrc,
  isTauri,
  productName: branding.productName,

  getNowPlaying: () => (isTauri() ? invokeCmd<NowPlaying>("get_now_playing") : Promise.resolve(mock.poll())),
  /** Browser-extension bridge: { tabs, provider host } — null without a bridge.
   * The web preview simulates a connected Spotify tab so the provider picker
   * and the live-dot state demo what the desktop app looks like bridged. */
  setVisualizerActive: (active: boolean): Promise<null> =>
    isTauri() ? invokeCmd<null>("set_visualizer_active", { active }) : Promise.resolve(null),
  systemAccent: (): Promise<string | null> =>
    isTauri() ? invokeCmd<string | null>("system_accent") : Promise.resolve(null),
  getExtStatus: (): Promise<ExtStatus | null> =>
    isTauri()
      ? invokeCmd("get_ext_status")
      : Promise.resolve({
          tabs: 1,
          provider: "open.spotify.com",
          providers: ["open.spotify.com"],
        }),
  /** Search and play in the user's open provider tab via Noctbeat Bridge;
   * false when no tab of that provider is connected. */
  catalogSearch: (query: string): Promise<CatalogSong[]> =>
    cachedCatalog(catalogSearchCache, catalogKey(query), () => {
      if (isTauri()) {
        return invokeCmd<CatalogSong[]>("catalog_search", { query }).then((value) => ({
          value,
          cacheable: true,
        }));
      }
      return fetch(
        `https://itunes.apple.com/search?media=music&entity=song&limit=200&term=${encodeURIComponent(query)}`,
      )
        .then((r) => r.json())
        .then((j: { results: Record<string, string & number>[] }) => ({
          value: j.results.map((r) => ({
            title: r.trackName,
            artist: r.artistName,
            album: r.collectionName,
            durationMs: r.trackTimeMillis,
            artworkUrl: String(r.artworkUrl100).replace("100x100bb", "300x300bb"),
            previewUrl: r.previewUrl ? String(r.previewUrl) : undefined,
            collectionArtist: r.collectionArtistName ? String(r.collectionArtistName) : undefined,
            discNumber: typeof r.discNumber === "number" ? r.discNumber : undefined,
            trackNumber: typeof r.trackNumber === "number" ? r.trackNumber : undefined,
            collectionId: typeof r.collectionId === "number" ? r.collectionId : undefined,
          })),
          cacheable: true,
        }))
        .catch(() => ({
          value: DEMO_PLAYLIST.map(([title, artist, album, durationMs, artworkUrl]) => ({
            title,
            artist,
            album,
            durationMs,
            artworkUrl,
          })),
          // The demo fallback is a preview convenience, not a valid answer for
          // this query; never let it mask the real catalog after reconnecting.
          cacheable: false,
        }));
    }),
  catalogCollection: (collectionId: number): Promise<CatalogSong[]> =>
    cachedCatalog(catalogCollectionCache, String(collectionId), () => {
      if (isTauri()) {
        return invokeCmd<CatalogSong[]>("catalog_collection", { collectionId }).then((value) => ({
          value,
          cacheable: true,
        }));
      }
      return fetch(`https://itunes.apple.com/lookup?id=${collectionId}&entity=song&limit=200`)
        .then((r) => r.json())
        .then((j: { results: Record<string, string & number>[] }) => ({
          value: j.results.slice(1).map((r) => ({
            title: r.trackName,
            artist: r.artistName,
            album: r.collectionName,
            durationMs: r.trackTimeMillis,
            artworkUrl: String(r.artworkUrl100 ?? "").replace("100x100bb", "300x300bb"),
            previewUrl: r.previewUrl ? String(r.previewUrl) : undefined,
            collectionArtist: r.collectionArtistName ? String(r.collectionArtistName) : undefined,
            discNumber: typeof r.discNumber === "number" ? r.discNumber : undefined,
            trackNumber: typeof r.trackNumber === "number" ? r.trackNumber : undefined,
            collectionId: typeof r.collectionId === "number" ? r.collectionId : collectionId,
          })),
          cacheable: true,
        }))
        .catch(() => ({ value: [], cacheable: false }));
    }),
  extPlay: (provider: string, query: string): Promise<boolean> =>
    isTauri()
      ? invokeCmd<boolean>("ext_play", { provider, query })
      : Promise.resolve(provider === "spotify"),
  mediaControl: (cmd: Control) => {
    if (isTauri()) return invokeCmd<null>("media_control", { cmd });
    mock.control(cmd);
    return Promise.resolve(null);
  },
  getPalette: (artworkUrl: string) =>
    isTauri()
      ? invokeCmd<{ dominant: string; accents: string[] }>("get_palette", { artworkUrl })
      : Promise.resolve({ dominant: "#8b5cf6", accents: ["#7dd3fc", "#fda4af", "#fcd34d"] }),
  getLyrics: () =>
    isTauri() ? invokeCmd<LrcLine[] | null>("get_lyrics") : Promise.resolve<LrcLine[] | null>(DEMO_LRC),
  getSettings: () =>
    isTauri() ? invokeCmd<Settings>("get_settings") : Promise.resolve({ ...settingsStore }),
  patchSettings: (patch: SettingsPatch) => {
    if (isTauri()) return queueSettingsPatch(patch);
    settingsStore = { ...settingsStore, ...patch };
    emitMock("settings", settingsStore);
    return Promise.resolve(null);
  },
  setHudPinned: (pinned: boolean) => {
    if (isTauri()) return invokeCmd<null>("set_hud_pinned", { pinned });
    settingsStore = { ...settingsStore, hudAlwaysOnTop: pinned };
    emitMock("settings", settingsStore);
    return Promise.resolve(null);
  },
  hudStartDrag: () =>
    isTauri() ? invokeCmd<null>("hud_start_drag") : Promise.resolve(null),
  deskLyricsStartDrag: () =>
    isTauri() ? invokeCmd<null>("desk_lyrics_start_drag") : Promise.resolve(null),
  playerStartDrag: () =>
    isTauri() ? invokeCmd<null>("player_start_drag") : Promise.resolve(null),
  showPlayer: () => {
    if (isTauri()) return invokeCmd<null>("show_player");
    window.location.hash = "#/";
    return Promise.resolve(null);
  },
  /** Fullscreen the player window (karaoke / visualizer wallpaper mode). */
  toggleFullscreen: (): Promise<boolean> => {
    if (isTauri()) return invokeCmd<boolean>("toggle_fullscreen");
    return Promise.resolve(false);
  },
  isFullscreen: (): Promise<boolean> => {
    if (isTauri()) return invokeCmd<boolean>("window_is_fullscreen");
    return Promise.resolve(false);
  },
  getLicenseState: (): Promise<LicenseState> =>
    isTauri()
      ? invokeCmd<LicenseState>("get_license_state")
      : Promise.resolve({ state: "unlicensed" }),
  activateLicense: (key: string): Promise<LicenseState> =>
    isTauri()
      ? invokeCmd<LicenseState>("activate_license", { key })
      : Promise.resolve({ state: "invalid", reason: "license validation requires the desktop app" }),
  deactivateLicense: (): Promise<LicenseState> =>
    isTauri()
      ? invokeCmd<LicenseState>("deactivate_license")
      : Promise.resolve({ state: "unlicensed" }),
  /** Open an external https:// URL in the system browser. */
  openUrl: (url: string): Promise<null> =>
    isTauri() ? invokeCmd<null>("open_url", { url }) : (window.open(url, "_blank"), Promise.resolve(null)),
  /** Open the bundled bridge extension folder for a browser family. */
  openExtensionFolder: (browser: "chromium" | "firefox" = "chromium"): Promise<void> =>
    invokeCmd<void>("open_extension_folder", { browser }),
  seek: (positionMs: number) => {
    window.dispatchEvent(new Event("noctbeat-manual-seek"));
    if (isTauri()) return invokeCmd<null>("seek", { positionMs });
    mock.seek(positionMs);
    return Promise.resolve(null);
  },
  setVolume: (volume: number) => {
    if (isTauri()) return invokeCmd<null>("set_volume", { volume });
    previewVolume = Math.max(0, Math.min(1, volume));
    previewVolSubs.forEach((cb) => cb(previewVolume));
    emitMock("volume", previewVolume);
    return Promise.resolve(null);
  },
  setSpeed: (speed: number) =>
    isTauri() ? invokeCmd<null>("set_speed", { speed }) : Promise.resolve(null),
  getQueue: (): Promise<QueueState> =>
    isTauri()
      ? invokeCmd<QueueState>("get_queue")
      : Promise.resolve(mockQueueState()),
  playQueueIndex: (index: number) => {
    if (isTauri()) return invokeCmd<null>("play_queue_index", { index });
    mock.index = index;
    mock.positionMs = 0;
    mock.anchor = Date.now();
    mock.status = "playing";
    emitMock("queue", mockQueueState());
    return Promise.resolve(null);
  },
  setShuffle: (on: boolean): Promise<boolean> =>
    isTauri() ? invokeCmd<boolean>("set_shuffle", { on }) : Promise.resolve(on),
  getShuffle: (): Promise<boolean> =>
    isTauri() ? invokeCmd<boolean>("get_shuffle") : Promise.resolve(false),
  setRepeat: (mode: "off" | "all" | "one"): Promise<string> =>
    isTauri() ? invokeCmd<string>("set_repeat", { mode }) : Promise.resolve(mode),
  getRepeat: (): Promise<"off" | "all" | "one"> =>
    isTauri() ? invokeCmd<"off" | "all" | "one">("get_repeat") : Promise.resolve("off"),
  getVolume: (): Promise<number> =>
    isTauri() ? invokeCmd<number>("get_volume") : Promise.resolve(previewVolume),
  clearQueue: () => {
    if (isTauri()) return invokeCmd<null>("clear_queue");
    mock.playlist = [];
    emitMockQueueMutation();
    return Promise.resolve(null);
  },
  queueRemove: (index: number): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("queue_remove", { index });
    if (index !== mock.index) {
      mock.playlist.splice(index, 1);
      if (index < mock.index) mock.index -= 1;
      emitMockQueueMutation();
    }
    return Promise.resolve(null);
  },
  queueMove: (from: number, to: number): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("queue_move", { from, to });
    const [item] = mock.playlist.splice(from, 1);
    if (item) {
      mock.playlist.splice(to, 0, item);
      if (mock.index === from) mock.index = to;
      else if (from < to && mock.index > from && mock.index <= to) mock.index -= 1;
      else if (to < from && mock.index >= to && mock.index < from) mock.index += 1;
      emitMockQueueMutation();
    }
    return Promise.resolve(null);
  },
  enqueueFiles: (paths: string[]): Promise<number> => {
    if (isTauri()) return invokeCmd<number>("enqueue_files", { paths });
    return Promise.resolve(paths.length);
  },
  queuePromote: (index: number, next: boolean): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("queue_promote", { index, next });
    if (index === mock.index) return Promise.resolve(null);
    const len = mock.playlist.length;
    if (index >= len) return Promise.resolve(null);
    if (next) {
      /* Mirror the backend: remove-then-insert right after the cursor. */
      const [it] = mock.playlist.splice(index, 1);
      if (index < mock.index) mock.index -= 1;
      const target = mock.index + 1;
      mock.playlist.splice(target, 0, it);
    } else {
      const [it] = mock.playlist.splice(index, 1);
      if (index < mock.index) mock.index -= 1;
      mock.playlist.push(it);
    }
    emitMockQueueMutation();
    return Promise.resolve(null);
  },
  queueLineUp: (paths: string[], next: boolean): Promise<number> => {
    if (isTauri()) return invokeCmd<number>("queue_line_up", { paths, next });
    let added = 0;
    /* Mirrors the backend command: insertion behind the cursor reverses
       a forward-fed sequence, so play-next is fed in reverse. */
    const ordered = next ? [...paths].reverse() : paths;
    for (const p of ordered) {
      const m = p.match(/^\/demo\/(\d+)\.mp3$/);
      const di = m ? Number(m[1]) : -1;
      const src = di >= 0 ? DEMO_PLAYLIST[di] : undefined;
      if (!src) continue;
      const pos = mock.playlist.findIndex(([t, a]) => t === src[0] && a === src[1]);
      if (pos === mock.index) continue;
      if (pos >= 0) {
        const [it] = mock.playlist.splice(pos, 1);
        if (pos < mock.index) mock.index -= 1;
        const target = next ? mock.index + 1 : mock.playlist.length;
        mock.playlist.splice(target, 0, it);
      } else {
        added += 1;
        const target = next ? mock.index + 1 : mock.playlist.length;
        mock.playlist.splice(target, 0, [...src] as (typeof mock.playlist)[number]);
      }
    }
    emitMockQueueMutation();
    return Promise.resolve(added);
  },
  scanLibrary: (dir?: string) =>
    isTauri()
      ? invokeCmd<QueueItem[]>("scan_library", { dir: dir ?? null })
      : bridge.getQueue().then((q) => q.items),
  /** Read-only library scan — does not replace the playing queue. */
  libraryTracks: (dir?: string): Promise<QueueItem[]> =>
    isTauri()
      ? invokeCmd<QueueItem[]>("library_tracks", { dir: dir ?? null })
      : bridge.getQueue().then((q) => q.items),
  /** Replace the queue with `items` and play `index` (context play). */
  playItems: (items: QueueItem[], index: number): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("play_items", { items, index });
    mock.playlist = items.map(
      (i) =>
        [
          i.track.title,
          i.track.artist,
          i.track.album,
          i.track.durationMs,
          i.track.artworkUrl,
          DEMO_PLAYLIST.find(([t, a]) => t === i.track.title && a === i.track.artist)?.[5] ?? "",
        ] as [string, string, string, number, string, string],
    );
    mock.index = index;
    mock.positionMs = 0;
    mock.anchor = Date.now();
    mock.status = "playing";
    emitMockQueueMutation();
    return Promise.resolve(null);
  },
  resolveVideo: (artist: string, title: string): Promise<string | null> =>
    isTauri()
      ? invokeCmd<string | null>("ext_video", { artist, title })
          .catch(() => null)
          .then(
            (u) =>
              u ??
              /* the song plays elsewhere (Spotify/SoundCloud/local): reuse the
                 catalog music-video preview lookup for the backdrop */
              catalogVideoLookup(artist, title).catch(() => null),
          )
      : /* demo preview only: the real official video as a YouTube embed so
         * the videoclip backdrop plays audio + video outside Tauri; the app
         * embeds the video playing in the user's YouTube tab, muted. */
        Promise.resolve(
          (() => {
            const hit = DEMO_PLAYLIST.find(([t, a]) => t === title && a === artist);
            return hit
              ? `https://www.youtube-nocookie.com/embed/${hit[5]}?enablejsapi=1&rel=0&playsinline=1&controls=0&iv_load_policy=3`
              : null;
          })(),
        ),
  listOutputs: (): Promise<string[]> =>
    isTauri() ? invokeCmd<string[]>("list_outputs") : Promise.resolve([]),
  setOutputDevice: (name: string | null) => {
    if (isTauri()) return invokeCmd<null>("set_output_device", { name });
    settingsStore = { ...settingsStore, audioOutput: name };
    emitMock("settings", settingsStore);
    return Promise.resolve(null);
  },
  setEq: (preset: string, bands: number[]) => {
    if (isTauri()) return invokeCmd<null>("set_eq", { preset, bands });
    settingsStore = { ...settingsStore, eqPreset: preset, eqBands: bands };
    emitMock("settings", settingsStore);
    return Promise.resolve(null);
  },
  setFx: (mode: string) => {
    if (isTauri()) return invokeCmd<null>("set_fx", { mode });
    settingsStore = { ...settingsStore, soundFx: mode };
    emitMock("settings", settingsStore);
    return Promise.resolve(null);
  },
  /** Arm (minutes) or clear (null) the sleep timer. */
  setSleepTimer: (minutes: number | null): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("set_sleep_timer", { minutes });
    settingsStore = {
      ...settingsStore,
      sleepTimerEndsMs: minutes === null ? null : Date.now() + minutes * 60_000,
      sleepEndOfTrack: false,
    };
    listeners.get("settings")?.forEach((l) => l(settingsStore));
    return Promise.resolve(null);
  },
  /** Arm or clear the end-of-track sleep timer (local playback). */
  setSleepEndOfTrack: (armed: boolean): Promise<null> => {
    if (isTauri()) return invokeCmd<null>("set_sleep_end_of_track", { armed });
    settingsStore = {
      ...settingsStore,
      sleepEndOfTrack: armed,
      sleepTimerEndsMs: armed ? null : settingsStore.sleepTimerEndsMs,
    };
    listeners.get("settings")?.forEach((l) => l(settingsStore));
    return Promise.resolve(null);
  },
  /** Save the current theme as a shareable .nbtheme JSON. */
  exportTheme: (path: string): Promise<null> =>
    isTauri() ? invokeCmd<null>("export_theme", { path }) : Promise.resolve(null),
  /** Load + validate a theme file; mock returns a Rose demo theme. */
  importTheme: (path: string): Promise<ThemeSettings> =>
    isTauri()
      ? invokeCmd<ThemeSettings>("import_theme", { path })
      : Promise.resolve({ name: "rose", accent: null, accent2: null, dynamic: false }),
  pickThemeImport: async (): Promise<string | null> => {
    if (!isTauri()) return null;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const sel = await open({
      filters: [{ name: "Noctbeat theme", extensions: ["nbtheme", "json"] }],
    });
    return typeof sel === "string" ? sel : null;
  },
  pickThemeExport: async (name: string): Promise<string | null> => {
    if (!isTauri()) return null;
    const { save } = await import("@tauri-apps/plugin-dialog");
    return save({
      defaultPath: `${name}.nbtheme`,
      filters: [{ name: "Noctbeat theme", extensions: ["nbtheme", "json"] }],
    });
  },
  /** Export portable settings to a user-chosen JSON backup. */
  exportSettings: (path: string): Promise<null> =>
    isTauri() ? invokeCmd<null>("export_settings", { path }) : Promise.resolve(null),
  /** Restore portable settings through the normal settings-update path. */
  importSettings: (path: string): Promise<null> =>
    isTauri() ? invokeCmd<null>("import_settings", { path }) : Promise.resolve(null),
  pickSettingsExport: async (): Promise<string | null> => {
    if (!isTauri()) return null;
    const { save } = await import("@tauri-apps/plugin-dialog");
    return save({
      defaultPath: "noctbeat-settings.json",
      filters: [{ name: "Noctbeat settings", extensions: ["json"] }],
    });
  },
  pickSettingsImport: async (): Promise<string | null> => {
    if (!isTauri()) return null;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const sel = await open({
      filters: [{ name: "Noctbeat settings", extensions: ["json"] }],
    });
    return typeof sel === "string" ? sel : null;
  },
  /** Native file picker for a playlist file; null when cancelled or mocked. */
  pickPlaylist: async (): Promise<string | null> => {
    if (!isTauri()) return null;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const sel = await open({
      filters: [
        { name: "Playlist", extensions: ["m3u", "m3u8", "pls", "xspf"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    return typeof sel === "string" ? sel : null;
  },
  importPlaylist: (path: string): Promise<ImportResult> => {
    if (isTauri()) return invokeCmd<ImportResult>("import_playlist", { path });
    /* Mirror the real importer: remote rows are skipped, files append
       to the queue in order. */
    const pl = findPl(path);
    if (!pl) return Promise.resolve({ imported: 0, remote: 0, missing: 0 });
    let imported = 0;
    let remote = 0;
    for (const pt of pl.tracks) {
      if (pt.remote) {
        remote++;
        continue;
      }
      const hit = DEMO_PLAYLIST.find(([t, a]) => t === pt.title && a === pt.artist);
      mock.playlist.push(
        hit ?? [pt.title, pt.artist, "", pt.durationMs ?? 0, "", ""],
      );
      imported++;
    }
    emitMockQueueMutation();
    return Promise.resolve({ imported, remote, missing: 0 });
  },
  /** Write the queue as an .m3u8 in the music folder; returns the path. */
  exportPlaylist: (name: string): Promise<ExportResult> =>
    isTauri()
      ? invokeCmd<ExportResult>("export_playlist", { name })
      : Promise.resolve({ path: "/demo/playlist.m3u8", exported: 9, skippedRemote: 0 }),
  /** Playlist files at the top level of the music folder. */
  listPlaylists: (): Promise<PlaylistFile[]> =>
    isTauri()
      ? invokeCmd<PlaylistFile[]>("list_playlists")
      : Promise.resolve(mockPlaylistStore.map((m) => m.file)),
  /** Create an empty playlist file; returns its name + path. */
  createPlaylist: (name: string): Promise<PlaylistFile> => {
    if (isTauri()) return invokeCmd<PlaylistFile>("create_playlist", { name });
    const stem = name.trim() || "playlist";
    let path = `/demo/${stem}.m3u8`;
    let n = 2;
    while (findPl(path)) path = `/demo/${stem}-${n++}.m3u8`;
    const file = { name: path.split("/").pop()!.replace(/\.m3u8$/, ""), path };
    mockPlaylistStore.push({ file, tracks: [] });
    return Promise.resolve(file);
  },
  /** Rename a playlist file in place, keeping its extension. */
  renamePlaylist: (path: string, name: string): Promise<PlaylistFile> => {
    if (isTauri()) return invokeCmd<PlaylistFile>("rename_playlist", { path, name });
    const pl = findPl(path);
    if (pl) pl.file = { ...pl.file, name };
    return Promise.resolve({ name, path });
  },
  deletePlaylist: (path: string): Promise<void> => {
    if (isTauri()) return invokeCmd("delete_playlist", { path });
    const i = mockPlaylistStore.findIndex((m) => m.file.path === path);
    if (i >= 0) mockPlaylistStore.splice(i, 1);
    return Promise.resolve();
  },
  /** Every entry of a playlist file, in order — files and remote rows. */
  playlistTracks: (path: string): Promise<PlaylistTrack[]> =>
    isTauri()
      ? invokeCmd<PlaylistTrack[]>("playlist_tracks", { path })
      /* Copy: the view derives state by filtering/splicing the result —
         handing it the store's array would mutate both at once. */
      : Promise.resolve([...(findPl(path)?.tracks ?? [])]),
  /** Snapshot a playlist before a destructive edit so Undo can restore
      the exact original contents. */
  playlistBackup: (path: string): Promise<void> => {
    if (isTauri()) return invokeCmd("playlist_backup", { path });
    const pl = findPl(path);
    if (pl) {
      mockPlaylistBackups.set(path, {
        file: { ...pl.file },
        tracks: pl.tracks.map((tr) => ({ ...tr })),
      });
    }
    return Promise.resolve();
  },
  /** Restore the latest exact playlist backup. `requireMissing` is used
      when undoing deletion so a replacement playlist is never overwritten. */
  playlistRestoreBackup: (path: string, requireMissing = false): Promise<void> => {
    if (isTauri()) {
      return invokeCmd("playlist_restore_backup", { path, requireMissing });
    }
    const backup = mockPlaylistBackups.get(path);
    if (!backup) return Promise.reject(new Error("nothing to undo"));
    const existing = findPl(path);
    if (requireMissing && existing) {
      return Promise.reject(new Error("a playlist already exists at that path"));
    }
    mockPlaylistBackups.delete(path);
    if (existing) {
      existing.tracks = backup.tracks.map((tr) => ({ ...tr }));
    } else {
      mockPlaylistStore.push({
        file: { ...backup.file },
        tracks: backup.tracks.map((tr) => ({ ...tr })),
      });
    }
    return Promise.resolve();
  },
  /** Drop the entry at `index` from an .m3u/.m3u8 playlist. */
  playlistRemoveTrack: (path: string, index: number): Promise<void> => {
    if (isTauri()) return invokeCmd("playlist_remove_track", { path, index });
    findPl(path)?.tracks.splice(index, 1);
    return Promise.resolve();
  },
  /** Move the entry at `from` to position `to` and rewrite the file. */
  playlistMoveTrack: (path: string, from: number, to: number): Promise<void> => {
    if (isTauri()) return invokeCmd("playlist_move_track", { path, from, to });
    const pl = findPl(path);
    if (pl && from !== to && pl.tracks[from]) {
      const [m] = pl.tracks.splice(from, 1);
      pl.tracks.splice(to, 0, m);
    }
    return Promise.resolve();
  },
  /** Append local files to an .m3u/.m3u8 playlist; returns added count. */
  playlistAddTracks: (path: string, paths: string[]): Promise<number> => {
    if (isTauri()) return invokeCmd<number>("playlist_add_tracks", { path, paths });
    const pl = findPl(path);
    const local = paths.filter((p) => !/^(remote:|https?:)/i.test(p));
    if (pl)
      local.forEach((p) => {
        /* Re-resolve demo metadata by path — undo restores must come
           back with their title/artist, not the bare filename. The
           real backend reads tags off the file; the mock has no
           files, so it matches the demo playlist instead. */
        const m = p.match(/^\/demo\/(\d+)\.mp3$/);
        const demo = m ? DEMO_PLAYLIST[Number(m[1])] : undefined;
        pl.tracks.push(
          demo
            ? {
                title: demo[0],
                artist: demo[1],
                durationMs: demo[3],
                path: p,
                remote: false,
              }
            : {
                title: p.split("/").pop()?.replace(/\.[^.]+$/, "") ?? p,
                artist: "",
                durationMs: 0,
                path: p,
                remote: false,
              },
        );
      });
    return Promise.resolve(local.length);
  },
  getArtistStats: (artist: string): Promise<ArtistStats> =>
    isTauri()
      ? invokeCmd<ArtistStats>("get_artist_stats", { artist })
      : Promise.resolve({
          artist,
          plays: 3,
          totalMs: 700_000,
          tracks: mock.playlist
            .filter(([, a]) => a.toLowerCase() === artist.toLowerCase())
            .map(([title, a]) => ({ name: title, sub: a, plays: 3, ms: 700_000 })),
        }),
  getStats: (): Promise<Stats> => {
    if (isTauri()) return invokeCmd<Stats>("get_stats", { tzOffsets: localTzOffsetChanges() });
    // Deterministic sample so the page renders in browser dev.
    const day = 86_400_000;
    const today = Math.floor(Date.now() / day) * day;
    const mk = (i: number, ms: number): DayStat => ({
      date: new Date(today - i * day).toISOString().slice(0, 10),
      plays: i === 0 ? 5 : 0,
      ms,
    });
    return Promise.resolve({
      totalMs: 1_830_000,
      plays: 9,
      topTracks: DEMO_PLAYLIST.map(([title, artist], i) => ({
        name: title,
        sub: artist,
        plays: Math.max(0, 3 - i),
        ms: Math.max(30_000, 500_000 - i * 120_000),
      })),
      topArtists: [
        { name: "Violet Sector", sub: "", plays: 6, ms: 1_300_000 },
        { name: "Ultramar", sub: "", plays: 3, ms: 530_000 },
      ],
      days: Array.from({ length: 14 }, (_, i) => mk(13 - i, i === 13 ? 1_830_000 : 0)),
    });
  },
  clearHistory: () =>
    isTauri() ? invokeCmd<null>("clear_history") : Promise.resolve(null),
  storageInfo: (): Promise<StorageEntry[]> =>
    isTauri()
      ? invokeCmd<StorageEntry[]>("storage_info")
      : Promise.resolve([
          { key: "history", bytes: 80_000, files: 1, clearable: true },
          { key: "lyrics", bytes: 12_400, files: 3, clearable: true },
          { key: "artwork", bytes: 240_000, files: 2, clearable: true },
          { key: "settings", bytes: 1_000, files: 1, clearable: false },
        ]),
  clearStorage: (key: string): Promise<null> =>
    isTauri() ? invokeCmd<null>("clear_storage", { key }) : Promise.resolve(null),
  /** Newest-first unique plays (trackId is the file path for locals). */
  recentPlays: (limit = 12): Promise<PlayRecord[]> =>
    isTauri()
      ? invokeCmd<PlayRecord[]>("recent_plays", { limit })
      : Promise.resolve(
          mock.playlist.slice(0, limit).map(([title, artist], i) => ({
            trackId: `demo-${i}`,
            title,
            artist,
            source: "demo",
            durationMs: 200_000,
            msListened: 60_000,
            playedAtMs: Date.now() - (i + 1) * 3_600_000,
          })),
        ),
  listenStatus: (): Promise<ListenStatus> =>
    isTauri()
      ? invokeCmd<ListenStatus>("listen_status")
      : Promise.resolve(mockListen),
  /** Host a session; `web` routes through the public relay so friends on
      other networks can join. `name` falls back to a neutral host label. */
  listenHostStart: (name?: string, web?: boolean): Promise<ListenStatus> => {
    if (isTauri())
      return invokeCmd<ListenStatus>("listen_host_start", {
        name: name ?? null,
        web: web ?? null,
      });
    mockListen = {
      ...mockListen,
      hosting: true,
      hostAddr: web
        ? "https://noctbeat-relay.onrender.com/K7M4Q2XA"
        : "http://192.168.1.42:17894/abcdef0123456789",
      hostKey: web ? "K7M4Q2XA" : "abcdef0123456789",
      hostTransport: web ? "web" : "lan",
      hostName: name || "Noctbeat host",
      peers: 1,
      peerNames: ["Ana"],
      following: null,
      connection: "connected",
    };
    emitMock("listen", mockListen);
    return Promise.resolve(mockListen);
  },
  listenHostStop: (): Promise<ListenStatus> => {
    if (isTauri()) return invokeCmd<ListenStatus>("listen_host_stop");
    mockListen = { ...mockListen, hosting: false, hostAddr: null, hostKey: null, hostTransport: null, hostName: null, peers: 0, peerNames: [], connection: null };
    emitMock("listen", mockListen);
    return Promise.resolve(mockListen);
  },
  /** Join a friend's session by address (`ip`, `ip:port` or `http://…`). */
  listenJoin: (addr: string): Promise<ListenStatus> => {
    if (isTauri()) return invokeCmd<ListenStatus>("listen_join", { addr });
    if (!addr.trim()) return Promise.reject(new Error("empty address"));
    const code = normalizeListenCode(addr);
    mockListen = {
      ...mockListen,
      following: code
        ? `https://noctbeat-relay.onrender.com/${code}`
        : addr.startsWith("http")
          ? addr
          : `http://${addr}`,
      hosting: false,
      hostAddr: null,
      hostKey: null,
      hostTransport: null,
      peers: 0,
      peerNames: [],
      hostName: "Friend's session",
      connection: "connected",
      lastError: null,
    };
    emitMock("listen", mockListen);
    return Promise.resolve(mockListen);
  },
  listenLeave: (): Promise<ListenStatus> => {
    if (isTauri()) return invokeCmd<ListenStatus>("listen_leave");
    mockListen = { ...mockListen, following: null, hostName: null, missingTrack: null, peerNames: [], connection: null };
    emitMock("listen", mockListen);
    return Promise.resolve(mockListen);
  },
  getWrapped: (): Promise<Wrapped> => {
    if (isTauri()) return invokeCmd<Wrapped>("get_wrapped", { tzOffsets: localTzOffsetChanges() });
    const month = new Date().toISOString().slice(0, 7);
    return Promise.resolve({
      month,
      totalMs: 4_980_000,
      plays: 23,
      uniqueTracks: 9,
      uniqueArtists: 4,
      streakDays: 4,
      bestDay: { date: `${month}-12`, plays: 8, ms: 1_700_000 },
      topTracks: DEMO_PLAYLIST.slice(0, 5).map(([title, artist], i) => ({
        name: title,
        sub: artist,
        plays: 7 - i,
        ms: 1_100_000 - i * 160_000,
      })),
      topArtists: [
        { name: "Violet Sector", sub: "", plays: 9, ms: 2_100_000 },
        { name: "Ultramar", sub: "", plays: 6, ms: 1_400_000 },
        { name: "Velvet Fields", sub: "", plays: 5, ms: 900_000 },
      ],
    });
  },
};
