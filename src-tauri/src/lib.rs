//! Noctbeat Tauri shell: thin adapter over noctbeat-core.
//! Commands/event names are the contract in docs/CONTRACT.md.

use noctbeat_core::energy::{BeatDetector, EnergyUpdate};
use noctbeat_core::history::{
    play_threshold_ms, History, PlayRecord, Stats, TzOffsetChange, Wrapped,
};
use noctbeat_core::licensing::{LicenseClient, LicenseState, UreqHttp};
use noctbeat_core::listen::{self, SyncAction};
use noctbeat_core::lyrics::{active_line, LrcLine, LrclibClient, LyricsCache};
use noctbeat_core::media::{
    now_ms, sanitize_playback_rate, Control, DemoSource, NowPlaying, NowPlayingSource,
    PlaybackStatus, Track,
};
use noctbeat_core::palette::{extract_palette_bytes, Palette, PaletteCache, Rgb};
use noctbeat_core::player::{LocalPlayer, QueueItem, RepeatMode};

mod audio;
mod discord;
mod library_watch;
#[cfg(target_os = "linux")]
mod mpris;
mod playlists_cmds;
use noctbeat_core::settings::Settings;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{Emitter, Manager, State};

const POLL_ACTIVE_MS: u64 = 200;
const POLL_IDLE_MS: u64 = 1_000;

/// Generation-based wakeup for the playback poller. A plain condvar signal can
/// be missed when a command finishes just before the poller starts waiting;
/// the generation makes that wake persistent until the poller observes it.
#[derive(Default)]
pub(crate) struct PollerWake {
    state: Mutex<PollerWakeState>,
    cond: std::sync::Condvar,
}

#[derive(Default)]
struct PollerWakeState {
    generation: u64,
}

impl PollerWake {
    fn wake(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.generation = state.generation.wrapping_add(1);
        self.cond.notify_one();
    }

    fn wait_since(&self, generation: u64, timeout: std::time::Duration) -> u64 {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == generation {
            let (next, _) = match self.cond.wait_timeout(state, timeout) {
                Ok(v) => v,
                Err(e) => e.into_inner(),
            };
            state = next;
        }
        state.generation
    }
}

fn poller_wait_ms(np: &NowPlaying, energy: &EnergyUpdate, debounced_work_pending: bool) -> u64 {
    if np.status == PlaybackStatus::Playing || !energy_settled(energy) || debounced_work_pending {
        POLL_ACTIVE_MS
    } else {
        POLL_IDLE_MS
    }
}

fn poller_debounced_work_pending(state: &AppState) -> bool {
    let settings_pending = state
        .settings_save_pending
        .lock()
        .map(|p| p.is_some())
        .unwrap_or(false);
    let window_position_pending = state
        .hud_pos_pending
        .lock()
        .map(|p| p.is_some())
        .unwrap_or(false)
        || state
            .desk_lyrics_pos_pending
            .lock()
            .map(|p| p.is_some())
            .unwrap_or(false);
    settings_pending || window_position_pending
}

pub(crate) struct AppState {
    pub(crate) source: Mutex<Box<dyn NowPlayingSource>>,
    /// In-app player for local files; wins over `source` while active.
    pub(crate) player: Mutex<LocalPlayer>,
    /// Latest scrub/volume request awaiting application. Scrubbing emits a
    /// stream of commands; workers drain the newest target so an older
    /// worker can never win merely by reaching the player lock last.
    pub(crate) pending_seek: Mutex<Option<u64>>,
    pub(crate) pending_volume: Mutex<Option<f32>>,
    /// Serializes playlist read-modify-write commands now that they run on
    /// parallel blocking workers instead of the main thread.
    pub(crate) playlist_ops: Mutex<()>,
    /// Serializes device switching across both the playback swap and the
    /// settings write, so the persisted output cannot belong to an older switch.
    pub(crate) output_ops: Mutex<()>,
    /// Monotonic output-switch generations. Workers can reach the blocking
    /// pool out of invocation order; a superseded switch must not reapply
    /// its older device after a newer one completed.
    pub(crate) output_generation: std::sync::atomic::AtomicU64,
    pub(crate) output_applied: std::sync::atomic::AtomicU64,
    /// Arc-shared with the player's path resolver so settings edits reach it.
    pub(crate) settings: std::sync::Arc<Mutex<Settings>>,
    /// Exact pre-edit playlist bytes for the undo toast. Kept only in
    /// memory: undo is a session-scoped gesture, not a trash system.
    pub(crate) playlist_backups: Mutex<std::collections::HashMap<PathBuf, Vec<u8>>>,
    pub(crate) settings_path: PathBuf,
    pub(crate) beat: Mutex<BeatDetector>,
    pub(crate) last_energy: Mutex<EnergyUpdate>,
    /// Spectrum analysis is expensive compared with loudness/beat detection,
    /// so it only runs while the visualizer route is mounted.
    pub(crate) visualizer_active: std::sync::atomic::AtomicBool,
    /// Latest energy frame actually emitted to a visualizer. The activation
    /// command writes through this shared state so the poller cannot compare
    /// new frames against a stale frame from the visualizer's previous visit.
    pub(crate) last_energy_emitted: Mutex<Option<EnergyUpdate>>,
    pub(crate) lyrics: Mutex<Option<(String, Vec<LrcLine>)>>,
    pub(crate) lyrics_cache: LyricsCache,
    /// Coalesces simultaneous first-time LRCLIB fetches across webview windows.
    pub(crate) lyrics_jobs: Mutex<std::collections::HashMap<String, std::sync::Arc<LyricsJob>>>,
    /// Small shared cache so alternating tracks/windows do not repeatedly
    /// decode artwork and run k-means for the same image.
    pub(crate) palette_cache: Mutex<PaletteCache>,
    /// Coalesces simultaneous first-time extractions across webview windows.
    pub(crate) palette_jobs: Mutex<std::collections::HashMap<String, std::sync::Arc<PaletteJob>>>,
    pub(crate) license_path: PathBuf,
    /// Guards the one authoritative vendor revalidation spawned after the
    /// optimistic startup snapshot, shared by every webview window.
    pub(crate) license_refreshing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Serializes vendor/license-file mutations so the optimistic startup
    /// refresh cannot overwrite a concurrent activation or deactivation.
    pub(crate) license_ops: std::sync::Arc<Mutex<()>>,
    /// Latest HUD position reported by the Moved event, debounced before
    /// persisting so a drag does not write settings on every pixel.
    pub(crate) hud_pos_pending: Mutex<Option<((i32, i32), std::time::Instant)>>,
    /// Same debounce for the desktop-lyrics overlay window.
    pub(crate) desk_lyrics_pos_pending: Mutex<Option<((i32, i32), std::time::Instant)>>,
    /// Latest time a live audio control changed settings without writing them.
    /// Continuous EQ moves must retune immediately, but disk persistence is
    /// coalesced once the control stops moving.
    pub(crate) settings_save_pending: Mutex<Option<std::time::Instant>>,
    /// Concrete audio output, kept beside the trait object so the output
    /// device can be swapped live.
    pub(crate) rodio: Option<std::sync::Arc<audio::RodioOut>>,
    /// Metadata-aware audio tag cache shared by library scans, playlist
    /// imports, drag-and-drop and Listen with friends matching.
    pub(crate) tag_cache: Mutex<noctbeat_core::library::TagCache>,
    /// Listening history, persisted to history.json beside settings.
    pub(crate) history: Mutex<History>,
    /// Linux MPRIS server (media keys / DE widgets), set up in `setup`.
    #[cfg(target_os = "linux")]
    pub(crate) mpris: std::sync::OnceLock<mpris::MprisHandle>,
    pub(crate) history_path: PathBuf,
    /// session.json beside settings: queue + position for resume-on-launch.
    pub(crate) session_path: PathBuf,
    /// Last session snapshot successfully reflected on disk; avoids rewriting
    /// an unchanged paused/stopped queue every five seconds.
    pub(crate) session_writer: Mutex<SessionWriter>,
    /// Wall-clock time accumulated on the track currently playing.
    pub(crate) listen: Mutex<ListenTracker>,
    /// Discord Rich Presence client (idle unless a client id is configured).
    pub(crate) discord: Mutex<discord::DiscordRpc>,
    /// Listen Along host (None unless the user started a session).
    pub(crate) listen_host: Mutex<Option<AnyHost>>,
    /// Listen Along follower (None unless joined to a host's session).
    pub(crate) listen_follower: Mutex<Option<listen::Follower>>,
    /// Host track we already reported as unmatchable — avoids rescanning
    /// the library every sync tick.
    pub(crate) listen_missing: Mutex<Option<String>>,
    /// Host track whose library scan is already running on a blocking worker.
    pub(crate) listen_scanning: Mutex<Option<String>>,
    /// User-selected playback speed before a Listen session temporarily
    /// mirrored the host. Restored when the session ends or is lost.
    pub(crate) listen_saved_speed: Mutex<Option<f32>>,
    /// Last listen status emitted; the event only fires on change.
    pub(crate) listen_emitted: Mutex<String>,
    /// Tray icon handle for the live cover + beat ring (iBaila-style).
    pub(crate) tray: Mutex<Option<tauri::tray::TrayIcon>>,
    /// Bundled icon restored when the live icon is disabled.
    pub(crate) tray_default: Mutex<Option<tauri::image::Image<'static>>>,
    /// Arc-shared so the artwork fetch thread can store into it.
    pub(crate) tray_dyn: std::sync::Arc<Mutex<TrayDyn>>,
    /// Wakes the playback poller after user/backend commands so idle polling
    /// can be slow without making transport or queue feedback feel delayed.
    pub(crate) poller_wake: PollerWake,
    /// Demo mode exercises the full player surface: the mini-player HUD
    /// is unavailable there, uniformly — the preference itself is never
    /// mutated, so saving any other setting cannot leak the override
    /// into the user's real configuration.
    pub(crate) demo: bool,
}

/// Run synchronous work that can wait on player/source locks or touch the
/// filesystem outside both the webview main thread and Tokio's async workers.
pub(crate) async fn state_blocking<T, F>(app: &tauri::AppHandle, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, String> + Send + 'static,
{
    let task_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = task_app.state::<AppState>();
        let out = f(state.inner());
        // Slow idle polling is only safe if user actions can force an
        // immediate refresh. Commands are rare compared with poll ticks,
        // so waking after every blocking command is cheaper than keeping
        // a precise command-type matrix.
        state.poller_wake.wake();
        out
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn scan_library_cached(state: &AppState, dir: &str) -> Vec<QueueItem> {
    state
        .tag_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .scan(std::path::Path::new(dir))
}

pub(crate) fn tag_track_cached(state: &AppState, path: &std::path::Path) -> Track {
    state
        .tag_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .track(path)
}

/// Accumulates wall-clock listening per track; on change/stop the stretch
/// becomes a PlayRecord once it passes `play_threshold_ms`.
/// One normal poll interval can straddle a pause/track end, so listening
/// credit is approximate. It is still capped at the scheduler's longest
/// normal interval: without that, a suspended machine could turn hours of
/// sleep into listening time on its first post-wake sample.
const MAX_LISTEN_TICK_MS: u64 = 1_000;

#[derive(Default)]
struct ListenTracker {
    track: Option<Track>,
    source: String,
    ms: u64,
    since_ms: u64,
    last_reported_pos_ms: Option<u64>,
    was_playing: bool,
    /// Private session: playback remains audible, but no part of it may be
    /// converted into a persisted PlayRecord.
    private: bool,
    /// Current playback identity observed while private mode is on.
    private_track_id: Option<String>,
    /// Track whose pre-toggle position must not be re-credited when private
    /// mode ends mid-playback.
    suppress_head_start_for: Option<String>,
}

impl ListenTracker {
    fn clear_listen(&mut self) {
        self.track = None;
        self.source.clear();
        self.ms = 0;
        self.since_ms = 0;
        self.last_reported_pos_ms = None;
        self.was_playing = false;
    }

    /// A privacy toggle drops the in-flight listen in both directions: enabling
    /// it must not write the already-open private stretch later, and disabling
    /// it starts accounting cleanly at the next observed playback state.
    fn set_private(&mut self, private: bool) {
        if self.private != private {
            if private {
                self.private_track_id = self.track.as_ref().map(|t| t.id.clone());
                self.suppress_head_start_for = None;
            } else {
                self.suppress_head_start_for = self.private_track_id.take();
            }
            self.private = private;
            self.clear_listen();
        }
    }

    /// Returns true when this update recorded a finished play.
    fn update(
        &mut self,
        np: &NowPlaying,
        tick_ms: u64,
        hist: &Mutex<History>,
        path: &std::path::Path,
    ) -> bool {
        if self.private {
            if np.status == PlaybackStatus::Stopped {
                // Player snapshots can retain the just-finished track's
                // metadata. That identity is not an ongoing private playback,
                // so a later replay must not inherit head-start suppression.
                self.private_track_id = None;
            } else if let Some(track) = np.track.as_ref() {
                self.private_track_id = Some(track.id.clone());
            }
            return false;
        }
        // The elapsed interval belongs to the state observed at its start.
        // Crediting it before boundary/stop handling both avoids counting an
        // idle lead-in (the previous state was not playing) and preserves the
        // final interval when a short track reaches its end between polls.
        if self.was_playing {
            self.ms += tick_ms.min(MAX_LISTEN_TICK_MS);
        }
        // Stopped (even with track metadata still attached) ends the
        // listen: flush it and stay idle instead of buffering forever.
        if np.status == PlaybackStatus::Stopped {
            self.suppress_head_start_for = None;
            let flushed = self.flush(hist, path);
            self.ms = 0;
            return flushed;
        }
        // Boundary: the track id changed, or the position rewound — repeat
        // and restart reset it near zero. Only positions reported by the source
        // move the rewind reference: extrapolated positions are predictions, so
        // treating their later corrections as user seeks would split buffered or
        // paused plays. A >2 s reported user seek-back still reads as a new play.
        let same_track = matches!((&self.track, &np.track), (Some(a), Some(b)) if a.id == b.id);
        let reported_pos = np.source_position_ms.unwrap_or(np.position_ms);
        let rewound = same_track
            && self
                .last_reported_pos_ms
                .is_some_and(|last| reported_pos + 2_000 < last);
        let boundary = !same_track || rewound;
        let mut flushed = false;
        if boundary {
            flushed = self.flush(hist, path);
            self.track = np.track.clone();
            self.source = np.source.clone();
            self.ms = 0;
            self.since_ms = np.updated_at_ms;
            self.last_reported_pos_ms = None;
            self.was_playing = false;
        }
        let playing = np.status == PlaybackStatus::Playing && np.track.is_some();
        let suppressing_private_head_start = self
            .suppress_head_start_for
            .as_deref()
            .is_some_and(|id| np.track.as_ref().is_some_and(|t| t.id == id));
        if self.suppress_head_start_for.is_some() && !suppressing_private_head_start {
            self.suppress_head_start_for = None;
        }
        // A newly discovered track may have started partway through the idle
        // poll. Near-zero positions recover that genuinely audible head start;
        // rewound repeats/scrubs are excluded so their seek destination does
        // not count as listening, and mid-track joins stay conservative. The
        // first public observation after private mode is different: everything
        // before the toggle was private and must not be re-credited.
        if playing && !self.was_playing && !same_track {
            if suppressing_private_head_start {
                self.suppress_head_start_for = None;
            } else {
                let rate = if np.playback_rate.is_finite() && np.playback_rate > 0.0 {
                    np.playback_rate as f64
                } else {
                    1.0
                };
                let audible_ms = reported_pos as f64 / rate;
                if audible_ms <= 2_000.0 {
                    self.ms += audible_ms as u64;
                }
            }
        }
        self.was_playing = playing;
        self.last_reported_pos_ms = Some(reported_pos);
        flushed
    }

    fn flush(&mut self, hist: &Mutex<History>, path: &std::path::Path) -> bool {
        self.last_reported_pos_ms = None;
        self.was_playing = false;
        if self.private {
            self.clear_listen();
            return false;
        }
        let Some(t) = self.track.take() else {
            return false;
        };
        if self.ms < play_threshold_ms(t.duration_ms) {
            return false;
        }
        let rec = PlayRecord {
            track_id: t.id,
            title: t.title,
            artist: t.artist,
            source: self.source.clone(),
            duration_ms: t.duration_ms,
            ms_listened: self.ms,
            played_at_ms: self.since_ms,
        };
        if let Ok(mut h) = hist.lock() {
            h.record(rec);
            let _ = h.save(path);
            return true;
        }
        false
    }
}

fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(&noctbeat_core::branding::branding().short_name)
}

/// The local player claims the transport while it is playing or paused;
/// otherwise whatever the OS reports (Spotify, browser, …) wins.
fn local_active(state: &AppState) -> bool {
    let Ok(p) = state.player.lock() else {
        return false;
    };
    if p.status() != PlaybackStatus::Stopped {
        return true;
    }
    if p.queue().is_empty() {
        return false;
    }
    // Stopped but holding a queue: claim the transport only when the
    // external source isn't reporting playback — Play then starts the
    // local queue instead of being routed away, without hijacking an
    // actively playing Spotify/browser session.
    drop(p);
    state
        .source
        .lock()
        .ok()
        .and_then(|mut s| s.poll_uncached().ok())
        .map(|np| np.status == PlaybackStatus::Stopped)
        .unwrap_or(true)
}

fn null_now_playing() -> NowPlaying {
    NowPlaying {
        track: None,
        status: PlaybackStatus::Stopped,
        position_ms: 0,
        playback_rate: 1.0,
        progressing: false,
        source_position_ms: None,
        source: "null".into(),
        updated_at_ms: now_ms(),
    }
}

fn poll_external_np(state: &AppState) -> Option<NowPlaying> {
    state.source.lock().ok().and_then(|mut s| s.poll().ok())
}

fn poll_np_routed(state: &AppState) -> (NowPlaying, bool) {
    let mut stopped_with_queue = false;
    let mut external_after_player_error = false;
    if let Ok(mut p) = state.player.lock() {
        if p.status() != PlaybackStatus::Stopped {
            match p.poll() {
                Ok(np) => return (np, true),
                Err(_) => external_after_player_error = true,
            }
        } else {
            stopped_with_queue = !p.queue().is_empty();
        }
    }
    if external_after_player_error || !stopped_with_queue {
        return (
            poll_external_np(state).unwrap_or_else(null_now_playing),
            false,
        );
    }

    // Stopped local queues only own the transport while the external source
    // is idle. Probe that source once per arbitration cycle: osascript/MPRIS/
    // bridge polls can spawn work or IPC, and repeating the same probe in
    // local_active + poll_np + sleep/MPRIS checks multiplied that cost.
    let external = poll_external_np(state);
    let external_idle = external
        .as_ref()
        .map(|np| np.status == PlaybackStatus::Stopped)
        .unwrap_or(true);
    if external_idle {
        if let Ok(mut p) = state.player.lock() {
            if let Ok(np) = p.poll() {
                return (np, true);
            }
        }
    }
    (external.unwrap_or_else(null_now_playing), false)
}

fn poll_np(state: &AppState) -> NowPlaying {
    poll_np_routed(state).0
}

#[tauri::command]
async fn get_now_playing(app: tauri::AppHandle) -> Result<NowPlaying, String> {
    state_blocking(&app, |state| Ok(poll_np(state))).await
}

/// Browser-extension bridge status for the provider picker: how many
/// music tabs are reporting right now and which provider host is active.
/// None when the running source has no extension layer (demo mode).
#[derive(serde::Serialize, Clone, PartialEq)]
struct ExtStatus {
    tabs: usize,
    provider: Option<String>,
    providers: Vec<String>,
}

#[tauri::command]
fn system_accent() -> Option<String> {
    read_system_accent()
}

#[cfg(target_os = "windows")]
fn read_system_accent() -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\DWM",
            "/v",
            "AccentColor",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let hex = text.split_whitespace().find(|w| w.starts_with("0x"))?;
    let v = u32::from_str_radix(&hex[2..], 16).ok()?;
    // DWORD is 0xAABBGGRR
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        v & 0xff,
        (v >> 8) & 0xff,
        (v >> 16) & 0xff
    ))
}

#[cfg(target_os = "macos")]
fn read_system_accent() -> Option<String> {
    let out = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleAccentColor"])
        .output()
        .ok()?;
    // Key absent = "Multicolor", which renders as blue.
    let code = if out.status.success() {
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<i32>()
            .unwrap_or(4)
    } else {
        4
    };
    let hex = match code {
        -1 => "#8e8e93",
        0 => "#ff453a",
        1 => "#ff9f0a",
        2 => "#ffd60a",
        3 => "#32d74b",
        5 => "#bf5af2",
        6 => "#ff375f",
        _ => "#0a84ff",
    };
    Some(hex.to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn read_system_accent() -> Option<String> {
    None
}

#[tauri::command]
async fn get_ext_status(app: tauri::AppHandle) -> Result<Option<ExtStatus>, String> {
    state_blocking(&app, |state| {
        let s = state.source.lock().map_err(|e| e.to_string())?;
        let providers = s.ext_providers();
        Ok(s.ext_status().map(|(tabs, provider)| ExtStatus {
            tabs,
            provider,
            providers,
        }))
    })
    .await
}

/// Search `query` in the user's open `provider` tab and play the first hit.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogSong {
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    artwork_url: String,
    preview_url: Option<String>,
    collection_artist: Option<String>,
    disc_number: Option<u64>,
    track_number: Option<u64>,
    collection_id: Option<u64>,
}

/// Song metadata for the Spotify-style search results (Apple's public
/// iTunes Search API: free, keyless). Playback is resolved separately
/// through the chosen provider.
#[tauri::command]
async fn catalog_search(query: String) -> Result<Vec<CatalogSong>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let v: serde_json::Value = ureq::get("https://itunes.apple.com/search")
            .query("term", &query)
            .query("media", "music")
            .query("entity", "song")
            .query("limit", "200")
            .timeout(std::time::Duration::from_secs(8))
            .call()
            .map_err(|e| e.to_string())?
            .into_string()
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_str(&b).map_err(|e| e.to_string()))?;
        let s = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or_default().to_string();
        Ok(v["results"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|r| CatalogSong {
                title: s(r, "trackName"),
                artist: s(r, "artistName"),
                album: s(r, "collectionName"),
                duration_ms: r["trackTimeMillis"].as_u64().unwrap_or(0),
                artwork_url: s(r, "artworkUrl100").replace("100x100bb", "300x300bb"),
                preview_url: r["previewUrl"].as_str().map(|u| u.to_string()),
                collection_artist: r["collectionArtistName"].as_str().map(|u| u.to_string()),
                disc_number: r["discNumber"].as_u64(),
                track_number: r["trackNumber"].as_u64(),
                collection_id: r["collectionId"].as_u64(),
            })
            .filter(|c| !c.title.is_empty())
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn catalog_collection(collection_id: u64) -> Result<Vec<CatalogSong>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let v: serde_json::Value = ureq::get("https://itunes.apple.com/lookup")
            .query("id", &collection_id.to_string())
            .query("entity", "song")
            .query("limit", "200")
            .timeout(std::time::Duration::from_secs(8))
            .call()
            .map_err(|e| e.to_string())?
            .into_string()
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_str(&b).map_err(|e| e.to_string()))?;
        let s = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or_default().to_string();
        Ok(v["results"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|r| r["wrapperType"].as_str() == Some("track"))
            .map(|r| CatalogSong {
                title: s(r, "trackName"),
                artist: s(r, "artistName"),
                album: s(r, "collectionName"),
                duration_ms: r["trackTimeMillis"].as_u64().unwrap_or(0),
                artwork_url: s(r, "artworkUrl100").replace("100x100bb", "300x300bb"),
                preview_url: r["previewUrl"].as_str().map(|u| u.to_string()),
                collection_artist: r["collectionArtistName"].as_str().map(|u| u.to_string()),
                disc_number: r["discNumber"].as_u64(),
                track_number: r["trackNumber"].as_u64(),
                collection_id: r["collectionId"].as_u64(),
            })
            .filter(|c| !c.title.is_empty())
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Official YouTube embed of the video playing in the user's tab, for the
/// stage backdrop. None for other providers and local files.
#[tauri::command]
async fn ext_video(
    app: tauri::AppHandle,
    artist: String,
    title: String,
) -> Result<Option<String>, String> {
    state_blocking(&app, move |state| {
        let id = state
            .source
            .lock()
            .map_err(|e| e.to_string())?
            .ext_video_id(&artist, &title);
        Ok(id.map(|id| youtube_embed_url(&id)))
    })
    .await
}

fn youtube_embed_url(id: &str) -> String {
    format!(
        "https://www.youtube-nocookie.com/embed/{id}?enablejsapi=1&rel=0&playsinline=1&controls=0&iv_load_policy=3"
    )
}

fn catalog_video_score(candidate: &str, want: &str) -> i32 {
    let norm = |x: &str| {
        x.to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (candidate, want) = (norm(candidate), norm(want));
    if candidate == want {
        3
    } else if candidate.starts_with(&want) || want.starts_with(&candidate) {
        2
    } else if candidate.contains(&want) {
        1
    } else {
        0
    }
}

/// Public catalog music-video preview for a track whose audio does not come
/// from a YouTube tab (Spotify/SoundCloud/local files). Apple's keyless
/// iTunes Search API exposes music-video preview assets; the stage
/// loops the preview behind the immersive visuals. This intentionally
/// replaces YouTube's deprecated search-list embed with a catalog source we
/// can identify and attribute.
#[tauri::command]
async fn catalog_video(artist: String, title: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let query = format!("{artist} {title}");
        let v: serde_json::Value = ureq::get("https://itunes.apple.com/search")
            .query("term", &query)
            .query("media", "musicVideo")
            .query("limit", "12")
            .query("country", "US")
            .timeout(std::time::Duration::from_secs(8))
            .call()
            .map_err(|e| e.to_string())?
            .into_string()
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_str(&b).map_err(|e| e.to_string()))?;
        let want_title = title.as_str();
        let want_artist = artist.as_str();
        Ok(v["results"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|r| r["kind"].as_str() == Some("music-video"))
            .filter_map(|r| {
                let preview = r["previewUrl"].as_str()?.to_string();
                let candidate_title = r["trackName"].as_str().unwrap_or_default();
                let candidate_artist = r["artistName"].as_str().unwrap_or_default();
                let score = catalog_video_score(candidate_title, want_title) * 4
                    + catalog_video_score(candidate_artist, want_artist);
                (score >= 4).then_some((score, preview))
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, preview)| preview))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn ext_play(app: tauri::AppHandle, provider: String, query: String) -> Result<bool, String> {
    state_blocking(&app, move |state| {
        let sent = state
            .source
            .lock()
            .map_err(|e| e.to_string())?
            .play_in_tab(&provider, &query);
        // The tab takes over: silence the local player so audio and transport
        // don't stay attached to the local queue.
        if sent {
            if let Ok(mut p) = state.player.lock() {
                if p.status() != PlaybackStatus::Stopped {
                    p.stop();
                }
            }
        }
        Ok(sent)
    })
    .await
}

fn sorted_tz_offsets(mut tz_offsets: Vec<TzOffsetChange>) -> Vec<TzOffsetChange> {
    tz_offsets.sort_by_key(|change| change.at_ms);
    tz_offsets
}

#[tauri::command]
fn get_stats(state: State<AppState>, tz_offsets: Vec<TzOffsetChange>) -> Result<Stats, String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    Ok(h.stats_with_timezone(14, now_ms(), &sorted_tz_offsets(tz_offsets)))
}

/// Per-artist totals + full ranked track list (unlike stats()' top-10).
#[tauri::command]
fn get_artist_stats(
    state: State<AppState>,
    artist: String,
) -> Result<noctbeat_core::history::ArtistStats, String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    Ok(h.artist_stats(&artist))
}

/// Monthly recap (wrapped) for the calendar month containing now.
#[tauri::command]
fn get_wrapped(state: State<AppState>, tz_offsets: Vec<TzOffsetChange>) -> Result<Wrapped, String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    Ok(h.wrapped_with_timezone(now_ms(), &sorted_tz_offsets(tz_offsets)))
}

#[tauri::command]
fn clear_history(state: State<AppState>) -> Result<(), String> {
    let mut h = state.history.lock().map_err(|e| e.to_string())?;
    h.records.clear();
    let saved = h.save(&state.history_path);
    drop(h);
    // The in-flight listen predates the wipe: re-flushing it at track end
    // would resurrect history the user just asked to delete. Accounting
    // restarts cleanly at the next observed playback state.
    if let Ok(mut l) = state.listen.lock() {
        l.clear_listen();
    }
    saved.map_err(|e| e.to_string())
}

#[derive(Serialize, Clone)]
struct StorageEntry {
    key: String,
    bytes: u64,
    files: u64,
    clearable: bool,
}

/// Recursive best-effort size of a file or directory, in bytes and files.
fn storage_size(path: &std::path::Path) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
        } else {
            bytes += meta.len();
            files += 1;
        }
    }
    (bytes, files)
}

fn storage_entry(key: &str, path: std::path::PathBuf, clearable: bool) -> StorageEntry {
    let (bytes, files) = storage_size(&path);
    StorageEntry {
        key: key.to_string(),
        bytes,
        files,
        clearable,
    }
}

/// What the app stores on this device, for the settings storage section.
/// Everything lives under the config dir; nothing leaves the machine.
#[tauri::command]
fn storage_info() -> Vec<StorageEntry> {
    let dir = config_dir();
    vec![
        storage_entry("history", dir.join("history.json"), true),
        storage_entry("lyrics", dir.join("lyrics"), true),
        storage_entry("artwork", dir.join("art"), true),
        storage_entry("settings", dir.join("settings.json"), false),
    ]
}

/// Delete one regenerable storage category. Lyrics and artwork are pure
/// caches — they rebuild on the next fetch/scan, so clearing them is
/// always safe; history is the user's listening record and is only
/// cleared on explicit request.
#[tauri::command]
fn clear_storage(app: tauri::AppHandle, state: State<AppState>, key: String) -> Result<(), String> {
    let dir = config_dir();
    match key.as_str() {
        "history" => {
            let mut h = state.history.lock().map_err(|e| e.to_string())?;
            h.records.clear();
            let saved = h.save(&state.history_path);
            drop(h);
            if let Ok(mut l) = state.listen.lock() {
                l.clear_listen();
            }
            saved.map_err(|e| e.to_string())
        }
        "lyrics" | "artwork" => {
            let sub = if key == "lyrics" { "lyrics" } else { "art" };
            let target = dir.join(sub);
            if target.exists() {
                std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
            }
            if key == "artwork" {
                // Regenerate covers only for the queued tracks: artwork file
                // names are content-derived, so re-tagging rewrites the exact
                // paths the queue already references. The rest of the cache
                // stays deleted — freeing that space is the point of clearing
                // it — and rebuilds lazily on future scans. (The tag cache
                // treats missing artwork files as poisoned, which is what
                // forces re-extraction.)
                std::thread::spawn(move || {
                    let st = app.state::<AppState>();
                    let paths: Vec<std::path::PathBuf> = st
                        .player
                        .lock()
                        .map(|p| {
                            p.queue()
                                .iter()
                                .map(|it| it.path.clone())
                                .filter(|path| !path.contains("://"))
                                .map(std::path::PathBuf::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    for path in paths {
                        let _ = tag_track_cached(&st, &path);
                    }
                });
            }
            Ok(())
        }
        _ => Err(format!("storage key {key} is not clearable")),
    }
}

/// Newest-first unique plays (deduped by track) for "recently played".
#[tauri::command]
fn recent_plays(state: State<AppState>, limit: usize) -> Result<Vec<PlayRecord>, String> {
    let h = state.history.lock().map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    Ok(h.records
        .iter()
        .rev()
        .filter(|r| seen.insert(r.track_id.clone()))
        .take(limit.min(200))
        .cloned()
        .collect())
}

/// Transport routing shared by the IPC command, the tray menu and
/// global hotkeys: the local player when it holds the queue, the
/// external source otherwise.
fn media_control_inner(state: &AppState, cmd: Control) -> Result<(), String> {
    let out = if local_active(state) {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .control(cmd)
            .map_err(|e| e.to_string())
    } else {
        state
            .source
            .lock()
            .map_err(|e| e.to_string())?
            .control(cmd)
            .map_err(|e| e.to_string())
    };
    state.poller_wake.wake();
    out
}

/// Opening/decoding the next file must not run on the main or async-runtime
/// thread; the player mutex still serializes the transport operation itself.
#[tauri::command]
async fn media_control(app: tauri::AppHandle, cmd: Control) -> Result<(), String> {
    state_blocking(&app, move |state| media_control_inner(state, cmd)).await
}

#[tauri::command]
async fn seek(app: tauri::AppHandle, position_ms: u64) -> Result<(), String> {
    // Record the user's newest target before scheduling the worker. A stream
    // of scrub events can otherwise complete out of order on the blocking pool.
    if let Ok(mut pending) = app.state::<AppState>().pending_seek.lock() {
        *pending = Some(position_ms);
    }
    state_blocking(&app, move |state| {
        if !local_active(state) {
            if let Ok(mut pending) = state.pending_seek.lock() {
                if *pending == Some(position_ms) {
                    *pending = None;
                }
            }
            return Err("seek is only supported for local playback".into());
        }
        let mut player = state.player.lock().map_err(|e| e.to_string())?;
        let target = state.pending_seek.lock().map(|p| *p).unwrap_or(None);
        let Some(target) = target else {
            // A worker that reached the lock earlier already applied this
            // (or a newer) position.
            return Ok(());
        };
        let out = player.seek(target);
        if out.is_ok() {
            if let Ok(mut pending) = state.pending_seek.lock() {
                if *pending == Some(target) {
                    *pending = None;
                }
            }
        }
        out
    })
    .await
}

#[tauri::command]
async fn set_speed(app: tauri::AppHandle, speed: f32) -> Result<(), String> {
    state_blocking(&app, move |state| {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .set_speed(speed);
        Ok(())
    })
    .await
}

#[tauri::command]
async fn set_volume(app: tauri::AppHandle, volume: f32) -> Result<(), String> {
    if let Ok(mut pending) = app.state::<AppState>().pending_volume.lock() {
        *pending = Some(volume);
    }
    state_blocking(&app, move |state| {
        let mut player = state.player.lock().map_err(|e| e.to_string())?;
        let target = state.pending_volume.lock().map(|p| *p).unwrap_or(None);
        let Some(target) = target else {
            return Ok(());
        };
        player.set_volume(target);
        if let Ok(mut pending) = state.pending_volume.lock() {
            if (*pending).map(f32::to_bits) == Some(target.to_bits()) {
                *pending = None;
            }
        }
        Ok(())
    })
    .await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct QueueOut {
    items: Vec<QueueItem>,
    current_index: Option<usize>,
}

/// Last local playback context, persisted so the next launch can offer
/// "Continue Playing" paused where the user left off.
#[derive(Clone, Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SessionState {
    items: Vec<QueueItem>,
    index: Option<usize>,
    position_ms: u64,
    repeat: RepeatMode,
    shuffle: bool,
}

#[derive(PartialEq)]
struct SessionFileFingerprint {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn session_file_fingerprint_for(metadata: &std::fs::Metadata) -> SessionFileFingerprint {
    SessionFileFingerprint {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

fn session_file_fingerprint(path: &Path) -> Option<SessionFileFingerprint> {
    let metadata = std::fs::metadata(path).ok()?;
    metadata
        .is_file()
        .then(|| session_file_fingerprint_for(&metadata))
}

struct WrittenSession {
    session: SessionState,
    fingerprint: Option<SessionFileFingerprint>,
}

enum SessionWriteCache {
    Empty,
    Written(WrittenSession),
}

#[derive(Default)]
struct SessionWriter {
    reflected: Option<SessionWriteCache>,
}

#[derive(Debug, PartialEq, Eq)]
enum SessionWriteOutcome {
    Written,
    Removed,
    Unchanged,
    Failed,
}

impl SessionWriter {
    fn write(&mut self, path: &Path, snapshot: Option<SessionState>) -> SessionWriteOutcome {
        match snapshot {
            None => {
                if matches!(self.reflected, Some(SessionWriteCache::Empty)) && !path.exists() {
                    return SessionWriteOutcome::Unchanged;
                }
                let removed = match std::fs::remove_file(path) {
                    Ok(()) => true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                    Err(_) => false,
                };
                if removed {
                    self.reflected = Some(SessionWriteCache::Empty);
                    SessionWriteOutcome::Removed
                } else {
                    SessionWriteOutcome::Failed
                }
            }
            Some(session) => {
                if let Some(SessionWriteCache::Written(written)) = self.reflected.as_ref() {
                    if written.session == session
                        && written.fingerprint.is_some()
                        && written.fingerprint == session_file_fingerprint(path)
                    {
                        return SessionWriteOutcome::Unchanged;
                    }
                }
                let Ok(json) = serde_json::to_string(&session) else {
                    return SessionWriteOutcome::Failed;
                };
                let Ok(fingerprint) = atomic_write_text(path, &json) else {
                    return SessionWriteOutcome::Failed;
                };
                self.reflected = Some(SessionWriteCache::Written(WrittenSession {
                    session,
                    fingerprint: Some(fingerprint),
                }));
                SessionWriteOutcome::Written
            }
        }
    }
}

static SESSION_WRITE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn atomic_write_text(path: &Path, text: &str) -> std::io::Result<SessionFileFingerprint> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("session.json");
    let seq = SESSION_WRITE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));
    let write = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        use std::io::Write as _;
        file.write_all(text.as_bytes())?;
        drop(file);
        // The replacement keeps the temp file's length/mtime, so capture the
        // fingerprint before rename: a same-instant write by another instance
        // cannot make us cache metadata for content we did not write.
        let fingerprint = session_file_fingerprint_for(&std::fs::metadata(&tmp)?);
        std::fs::rename(&tmp, path)?;
        Ok(fingerprint)
    })();
    if write.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write
}

/// Write the player's queue + cursor + position to session.json; an
/// empty queue removes the file (nothing to continue). Paused/stopped
/// snapshots usually do not change between ticks, so unchanged content is
/// not rewritten and the actual replacement is atomic to avoid a truncated
/// resume file if the app dies mid-write.
fn write_session(state: &AppState) {
    // Capture inside the writer lock: a stalled periodic save must not write
    // an older queue after the exit flush has already persisted a newer one.
    if let Ok(mut writer) = state.session_writer.lock() {
        let snapshot = {
            let Ok(p) = state.player.lock() else { return };
            let (items, index, position_ms, repeat, shuffle) = p.session();
            if items.is_empty() {
                None
            } else {
                Some(SessionState {
                    items: items.to_vec(),
                    index,
                    position_ms,
                    repeat,
                    shuffle,
                })
            }
        };
        writer.write(&state.session_path, snapshot);
    }
}

/// Restore the saved session paused at its position — no file or
/// stream is opened until the user presses play.
fn restore_session(state: &AppState) {
    let resume = state
        .settings
        .lock()
        .map(|s| s.resume_on_launch)
        .unwrap_or(false);
    if !resume {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&state.session_path) else {
        return;
    };
    let Ok(s) = serde_json::from_str::<SessionState>(&text) else {
        return;
    };
    // Older sessions can hold `remote:` stream entries, which no longer
    // play; drop them and keep the cursor on the same local track.
    let is_remote = |i: &QueueItem| i.path.starts_with("remote:");
    let index = s
        .index
        .filter(|&i| s.items.get(i).is_some_and(|it| !is_remote(it)))
        .map(|i| i - s.items[..i].iter().filter(|it| is_remote(it)).count());
    let items: Vec<QueueItem> = s.items.into_iter().filter(|i| !is_remote(i)).collect();
    if items.is_empty() {
        return;
    }
    let position_ms = if index.is_some() { s.position_ms } else { 0 };
    if let Ok(mut p) = state.player.lock() {
        p.restore(items, index, position_ms, s.repeat, s.shuffle);
    }
}

#[tauri::command]
async fn get_queue(app: tauri::AppHandle) -> Result<QueueOut, String> {
    state_blocking(&app, |state| {
        let p = state.player.lock().map_err(|e| e.to_string())?;
        Ok(QueueOut {
            items: p.queue().to_vec(),
            current_index: p.current_index(),
        })
    })
    .await
}

/// Push the current queue to every window after a mutation, so panels
/// like the fullscreen "Continue Playing" list stay live.
pub(crate) fn emit_queue(app: &tauri::AppHandle, state: &AppState) {
    if let Ok(p) = state.player.lock() {
        let _ = app.emit(
            "queue",
            QueueOut {
                items: p.queue().to_vec(),
                current_index: p.current_index(),
            },
        );
    }
}

#[tauri::command]
async fn play_queue_index(app: tauri::AppHandle, index: usize) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .play_index(index)?;
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

/// Remove a queued track; removing the selected one is rejected.
#[tauri::command]
async fn queue_remove(app: tauri::AppHandle, index: usize) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .remove(index)?;
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

/// Append local files (from a webview drag & drop) to the queue,
/// deduped by path. Folders are expanded one level deep — a dropped
/// album folder should enqueue, not be skipped. Returns how many
/// tracks were added.
#[tauri::command]
async fn enqueue_files(app: tauri::AppHandle, paths: Vec<String>) -> Result<u32, String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        let mut files: Vec<PathBuf> = Vec::new();
        for raw in &paths {
            let p = PathBuf::from(raw);
            if p.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&p) {
                    let mut dir_files: Vec<PathBuf> = rd
                        .flatten()
                        .map(|e| e.path())
                        .filter(|f| f.is_file() && noctbeat_core::library::is_audio(f))
                        .collect();
                    dir_files.sort();
                    files.extend(dir_files);
                }
            } else if p.is_file() && noctbeat_core::library::is_audio(&p) {
                files.push(p);
            }
        }
        // Probe tags before taking the player mutex: even with the tag cache,
        // first-time decodes must not make transport commands wait behind a
        // dropped folder.
        let candidates: Vec<QueueItem> = files
            .into_iter()
            .map(|path| QueueItem {
                track: tag_track_cached(state, &path),
                path: path.to_string_lossy().into_owned(),
            })
            .collect();
        let mut added = 0u32;
        {
            let mut player = state.player.lock().map_err(|e| e.to_string())?;
            for item in candidates {
                if player.queue().iter().any(|i| i.path == item.path) {
                    continue;
                }
                player.add(item);
                added += 1;
            }
        }
        emit_queue(&emit_app, state);
        Ok(added)
    })
    .await
}

/// Line up local files in the play queue without touching playback:
/// `next` inserts them right after the playing track, otherwise they
/// go to the end. Paths already queued move instead of duplicating.
/// Mirrors enqueue_files' probing discipline — tags are read before
/// the player mutex so first-time decodes never block transport.
/// Returns how many paths were newly added (moves don't count).
#[tauri::command]
async fn queue_line_up(
    app: tauri::AppHandle,
    paths: Vec<String>,
    next: bool,
) -> Result<u32, String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        let candidates: Vec<QueueItem> = paths
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.is_file() && noctbeat_core::library::is_audio(p))
            .map(|path| QueueItem {
                track: tag_track_cached(state, &path),
                path: path.to_string_lossy().into_owned(),
            })
            .collect();
        let mut added = 0u32;
        {
            let mut player = state.player.lock().map_err(|e| e.to_string())?;
            /* add_next inserts each track directly behind the cursor, so a
            sequence fed in album order would come out reversed. Feed
            play-next in reverse so the album plays in order; add_end
            appends, which is already forward. */
            let ordered: Vec<&QueueItem> = if next {
                candidates.iter().rev().collect()
            } else {
                candidates.iter().collect()
            };
            for item in ordered {
                if !player.queue().iter().any(|i| i.path == item.path) {
                    added += 1;
                }
                if next {
                    player.add_next(item.clone());
                } else {
                    player.add_end(item.clone());
                }
            }
        }
        emit_queue(&emit_app, state);
        Ok(added)
    })
    .await
}

/// Move an existing queue row into a lined-up position: right after
/// the playing track (`next`) or to the end. Index-based — when the
/// same file sits in the queue twice, the clicked row is the one that
/// moves, not whichever copy a path lookup would find first.
#[tauri::command]
async fn queue_promote(app: tauri::AppHandle, index: usize, next: bool) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .promote_index(index, next)?;
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

/// Reorder the queue, keeping the cursor on the same track.
#[tauri::command]
async fn queue_move(app: tauri::AppHandle, from: usize, to: usize) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .move_item(from, to)?;
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

/// Toggle queue shuffle; applies to explicit Next and auto-advance.
#[tauri::command]
async fn set_shuffle(app: tauri::AppHandle, on: bool) -> Result<bool, String> {
    state_blocking(&app, move |state| {
        let mut p = state.player.lock().map_err(|e| e.to_string())?;
        p.set_shuffle(on);
        Ok(p.shuffle())
    })
    .await
}

#[tauri::command]
async fn get_shuffle(app: tauri::AppHandle) -> bool {
    state_blocking(&app, |state| {
        Ok(state.player.lock().map(|p| p.shuffle()).unwrap_or(false))
    })
    .await
    .unwrap_or(false)
}

/// Queue repeat: "off" | "all" | "one".
#[tauri::command]
async fn set_repeat(app: tauri::AppHandle, mode: String) -> Result<String, String> {
    let m = match mode.as_str() {
        "off" => RepeatMode::Off,
        "all" => RepeatMode::All,
        "one" => RepeatMode::One,
        other => return Err(format!("unknown repeat mode {other}")),
    };
    state_blocking(&app, move |state| {
        let mut p = state.player.lock().map_err(|e| e.to_string())?;
        p.set_repeat(m);
        Ok(format!("{:?}", p.repeat()).to_lowercase())
    })
    .await
}

#[tauri::command]
async fn get_repeat(app: tauri::AppHandle) -> String {
    state_blocking(&app, |state| {
        Ok(state
            .player
            .lock()
            .map(|p| format!("{:?}", p.repeat()).to_lowercase())
            .unwrap_or_else(|_| "off".into()))
    })
    .await
    .unwrap_or_else(|_| "off".into())
}

#[tauri::command]
async fn get_volume(app: tauri::AppHandle) -> f32 {
    state_blocking(&app, |state| {
        Ok(state.player.lock().map(|p| p.volume()).unwrap_or(1.0))
    })
    .await
    .unwrap_or(1.0)
}

#[tauri::command]
async fn clear_queue(app: tauri::AppHandle) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        state.player.lock().map_err(|e| e.to_string())?.clear();
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

/// Resolve the music dir: explicit `dir`, else `settings.music_dir`,
/// expanding a leading `~`. Error strings are shown to the user.
pub(crate) fn resolve_music_dir(state: &AppState, dir: Option<String>) -> Result<String, String> {
    let dir = dir.or_else(|| state.settings.lock().ok().and_then(|s| s.music_dir.clone()));
    // First-run zero-config: fall back to the conventional ~/Music folder so
    // scanning works before the user ever opens Settings.
    let dir = dir.or_else(default_music_dir);
    let Some(dir) = dir else {
        return Err("no music folder configured".into());
    };
    // Expand a leading ~ or ~/ against the user's home directory.
    let dir = if dir == "~" || dir.starts_with("~/") {
        match std::env::home_dir() {
            Some(h) => h.join(dir.trim_start_matches("~/")).display().to_string(),
            None => dir,
        }
    } else {
        dir
    };
    if !std::path::Path::new(&dir).is_dir() {
        return Err(format!("not a directory: {dir}"));
    }
    Ok(dir)
}

/// The conventional per-user music folder, when it exists (`~/Music`).
fn default_music_dir() -> Option<String> {
    let d = std::env::home_dir()?.join("Music");
    d.is_dir().then(|| d.display().to_string())
}

/// Scan `dir` (or the configured music dir) and replace the play queue.
#[tauri::command]
async fn scan_library(
    app: tauri::AppHandle,
    dir: Option<String>,
) -> Result<Vec<QueueItem>, String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        let dir = resolve_music_dir(state, dir)?;
        let items = scan_library_cached(state, &dir);
        {
            let mut player = state.player.lock().map_err(|e| e.to_string())?;
            player.set_queue(items.clone());
        }
        emit_queue(&emit_app, state);
        // A rescan can move or delete files; library browsers (home
        // mixes, artist rows) refresh off this event instead of keeping
        // their first snapshot forever.
        let _ = emit_app.emit("library", items.len());
        Ok(items)
    })
    .await
}

/// Read-only scan: returns the library without replacing the queue
/// (artist/album views browse without clobbering playback).
#[tauri::command]
async fn library_tracks(
    app: tauri::AppHandle,
    dir: Option<String>,
) -> Result<Vec<QueueItem>, String> {
    state_blocking(&app, move |state| {
        let dir = resolve_music_dir(state, dir)?;
        Ok(scan_library_cached(state, &dir))
    })
    .await
}

/// Replace the queue with `items` and start playing `index`
/// (artist/album context play — the queue becomes that track list).
#[tauri::command]
async fn play_items(
    app: tauri::AppHandle,
    items: Vec<QueueItem>,
    index: usize,
) -> Result<(), String> {
    let emit_app = app.clone();
    state_blocking(&app, move |state| {
        if index >= items.len() {
            return Err(format!("no item at index {index}"));
        }
        /* Fail before replacing the queue: a moved/deleted file must not
        wipe the listener's current queue and playback. */
        let target = &items[index];
        if !target.path.contains("://")
            && !target.path.starts_with("remote:")
            && !std::path::Path::new(&target.path).exists()
        {
            return Err(format!("track file is missing: {}", target.path));
        }
        {
            let mut p = state.player.lock().map_err(|e| e.to_string())?;
            // Atomic: an undecodable first track errors before the
            // listener's queue and playback are touched.
            p.play_new_queue(items, index)?;
        }
        emit_queue(&emit_app, state);
        Ok(())
    })
    .await
}

fn defer_settings_save(state: &AppState) {
    if let Ok(mut pending) = state.settings_save_pending.lock() {
        *pending = Some(std::time::Instant::now());
    }
}

/// Persist live audio-control changes once they have been quiet for 300ms.
/// The in-memory settings and emitted state update immediately; only the disk
/// write is deferred, so dragging an EQ band cannot turn into dozens of saves.
fn write_deferred_settings(state: &AppState, force: bool) {
    let at = {
        let Ok(pending) = state.settings_save_pending.lock() else {
            return;
        };
        match *pending {
            Some(at) if force || at.elapsed() > std::time::Duration::from_millis(300) => at,
            _ => return,
        }
    };
    let saved = if let Ok(s) = state.settings.lock() {
        match s.save(&state.settings_path) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("deferred settings save failed: {error}");
                false
            }
        }
    } else {
        false
    };
    if let Ok(mut pending) = state.settings_save_pending.lock() {
        if *pending == Some(at) {
            /* A failed write must stay pending so the exit flush can retry it;
            spacing the timestamp avoids a disk-error retry every poller tick. */
            *pending = if saved {
                None
            } else {
                Some(std::time::Instant::now())
            };
        }
    }
}

fn flush_deferred_settings_save(app: &tauri::AppHandle) {
    write_deferred_settings(&app.state::<AppState>(), false);
}

/// Retune the live EQ (dB per band) immediately and coalesce persistence.
#[tauri::command]
fn set_eq(app: tauri::AppHandle, preset: String, bands: Vec<f32>) -> Result<(), String> {
    let state = app.state::<AppState>();
    if let Some(rodio) = &state.rodio {
        rodio.eq().set(&bands);
    }
    let mut s = state.settings.lock().map_err(|e| e.to_string())?;
    s.eq_preset = preset;
    s.eq_bands = bands;
    defer_settings_save(&state);
    let _ = app.emit("settings", s.clone());
    Ok(())
}

/// Switch the live sound-FX mode (off/reverb/8d/echo) immediately and
/// coalesce persistence.
#[tauri::command]
fn set_fx(app: tauri::AppHandle, mode: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    if let Some(rodio) = &state.rodio {
        rodio.fx().set(&mode);
    }
    let mut s = state.settings.lock().map_err(|e| e.to_string())?;
    s.sound_fx = noctbeat_core::fx::mode_name(noctbeat_core::fx::mode_from_name(&mode)).into();
    defer_settings_save(&state);
    let _ = app.emit("settings", s.clone());
    Ok(())
}

/// Write the current theme (preset + manual accents + dynamic flag) as a
/// shareable .nbtheme JSON — the seed of the theme marketplace.
#[tauri::command]
fn export_theme(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let s = state.settings.lock().map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&s.theme).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

/// Parse + validate a theme file. Accents must be hex colors or null; a
/// bad file is rejected instead of silently mangling the look.
#[tauri::command]
fn import_theme(path: String) -> Result<noctbeat_core::settings::ThemeSettings, String> {
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let t: noctbeat_core::settings::ThemeSettings =
        serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let hex = |c: &Option<String>| {
        c.as_ref()
            .map(|v| {
                v.starts_with('#')
                    && matches!(v.len(), 4 | 7 | 9)
                    && v[1..].chars().all(|c| c.is_ascii_hexdigit())
            })
            .unwrap_or(true)
    };
    if !hex(&t.accent) || !hex(&t.accent2) || t.name.is_empty() || t.name.len() > 40 {
        return Err("invalid theme file".into());
    }
    Ok(t)
}

/// Settings export excludes secrets and machine/transient state. The rest is
/// portable user preference data: theme, lyrics, EQ, playback and app options.
fn portable_settings_value(s: &Settings) -> Result<serde_json::Value, String> {
    let mut value = serde_json::to_value(s).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.remove("licenseKey");
        obj.remove("audioOutput");
        obj.remove("hudPosition");
        obj.remove("deskLyricsPosition");
        obj.remove("sleepTimerEndsMs");
        obj.remove("sleepEndOfTrack");
    }
    Ok(value)
}

const SETTINGS_BACKUP_KIND: &str = "noctbeat-settings-backup";
const SETTINGS_BACKUP_VERSION: u32 = 1;

/// Versioned backup envelope: metadata can evolve without confusing it with
/// the persisted settings file itself.
fn settings_backup_value(app_version: &str, s: &Settings) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "kind": SETTINGS_BACKUP_KIND,
        "backupVersion": SETTINGS_BACKUP_VERSION,
        "app": "noctbeat",
        "appVersion": app_version,
        "exportedAtMs": now_ms(),
        "settings": portable_settings_value(s)?,
    }))
}

/// Parse both the versioned envelope and the initial bare-settings backup
/// format. Newer backup or settings schemas are refused rather than partially
/// interpreted by an older app.
fn parse_settings_backup(raw: &str) -> Result<Settings, String> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let settings_value = if value.get("settings").is_some() {
        if value.get("kind").and_then(|v| v.as_str()) != Some(SETTINGS_BACKUP_KIND) {
            return Err("not a Noctbeat settings backup".into());
        }
        let backup_version = value
            .get("backupVersion")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| "invalid settings backup".to_string())?;
        if backup_version > SETTINGS_BACKUP_VERSION as u64 {
            return Err("settings backup is from a newer Noctbeat version".into());
        }
        value
            .get("settings")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    } else {
        value
    };
    let incoming: Settings = serde_json::from_value(settings_value).map_err(|e| e.to_string())?;
    if incoming.version > noctbeat_core::settings::CURRENT_VERSION {
        return Err("settings file is from a newer Noctbeat version".into());
    }
    Ok(incoming)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || (a
            .canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(x, y)| x == y))
}

/// Write a portable settings backup chosen by the user.
#[tauri::command]
fn export_settings(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let target = PathBuf::from(&path);
    if same_path(&target, &state.settings_path) {
        return Err("choose a separate backup file, not the live settings file".into());
    }
    let s = state.settings.lock().map_err(|e| e.to_string())?;
    let value = settings_backup_value(&app.package_info().version.to_string(), &s)?;
    std::fs::write(
        target,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

/// Machine-local and secret state is intentionally absent from portable
/// backups. Keep the current device's values when applying one instead of
/// erasing the license or remembered window placement.
fn preserve_machine_settings(incoming: &mut Settings, current: &Settings) {
    incoming.license_key = current.license_key.clone();
    incoming.audio_output = current.audio_output.clone();
    incoming.hud_position = current.hud_position;
    incoming.desk_lyrics_position = current.desk_lyrics_position;
    incoming.sleep_timer_ends_ms = current.sleep_timer_ends_ms;
    // Transient armed timer state is machine-local like the minute deadline.
    incoming.sleep_end_of_track = current.sleep_end_of_track;
}

/// Whole settings objects can be rendered stale by one webview, while these
/// fields are owned by dedicated commands or window-position flushers.
/// Preserve them so an unrelated save cannot rewind a newer EQ/output/pin or
/// forget where the user left a floating window.
fn preserve_command_owned_settings(incoming: &mut Settings, current: &Settings) {
    preserve_machine_settings(incoming, current);
    incoming.hud_always_on_top = current.hud_always_on_top;
    incoming.eq_preset = current.eq_preset.clone();
    incoming.eq_bands = current.eq_bands.clone();
    incoming.sound_fx = current.sound_fx.clone();
}

const COMMAND_OWNED_SETTINGS_KEYS: &[&str] = &[
    "version",
    "licenseKey",
    "audioOutput",
    "hudAlwaysOnTop",
    "hudPosition",
    "deskLyricsPosition",
    "sleepTimerEndsMs",
    "sleepEndOfTrack",
    "eqPreset",
    "eqBands",
    "soundFx",
];

fn continuous_settings_patch(patch: &serde_json::Value) -> bool {
    patch.as_object().is_some_and(|obj| {
        !obj.is_empty()
            && obj
                .keys()
                .all(|key| matches!(key.as_str(), "glassOpacity" | "crossfadeMs"))
    })
}

/// Merge a partial webview settings patch into the current object. Unknown,
/// malformed and command-owned keys are rejected instead of silently becoming
/// no-ops or rewinding state owned by another command.
fn merge_settings_patch(current: &Settings, patch: &serde_json::Value) -> Result<Settings, String> {
    let patch_obj = patch
        .as_object()
        .ok_or_else(|| "settings patch must be an object".to_string())?;
    let mut value = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let obj = value
        .as_object_mut()
        .ok_or_else(|| "settings must serialize to an object".to_string())?;
    for (key, val) in patch_obj {
        if COMMAND_OWNED_SETTINGS_KEYS.contains(&key.as_str()) {
            return Err(format!("{key} is owned by its dedicated settings command"));
        }
        if !obj.contains_key(key) {
            return Err(format!("unknown settings key: {key}"));
        }
        obj.insert(key.clone(), val.clone());
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Restore a settings backup through the normal settings-application path so
/// windows, vibrancy, crossfade and listeners react exactly as they do for a
/// manual settings save. Unlike a normal webview save, a backup intentionally
/// restores command-owned preferences such as EQ/FX. Future-version files are
/// rejected instead of being partially interpreted by an older app.
#[tauri::command]
fn import_settings(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let incoming = parse_settings_backup(&raw)?;
    apply_settings(app, incoming, false)
}

/// Arm or clear the sleep timer. `minutes` sets an absolute deadline
/// (persisted, so a relaunch still honors it); `None` clears it.
#[tauri::command]
fn set_sleep_timer(app: tauri::AppHandle, minutes: Option<u64>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut s = state.settings.lock().map_err(|e| e.to_string())?;
    s.sleep_timer_ends_ms = minutes.map(|m| now_ms() + m.saturating_mul(60_000));
    // The minute deadline and the end-of-track timer are mutually exclusive:
    // arming (or turning off) one disarms the other.
    s.sleep_end_of_track = false;
    s.save(&state.settings_path).map_err(|e| e.to_string())?;
    let _ = app.emit("settings", s.clone());
    // Sync the player immediately: waiting for the next poller tick could
    // miss the boundary of a track ending right now.
    if let Ok(mut p) = state.player.lock() {
        p.set_pause_at_end(false);
    }
    Ok(())
}

/// Arm or clear the end-of-track sleep timer (local playback): when the
/// current track finishes naturally, playback pauses instead of advancing.
/// Arming it clears any minute deadline — the two are mutually exclusive.
#[tauri::command]
fn set_sleep_end_of_track(app: tauri::AppHandle, armed: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut s = state.settings.lock().map_err(|e| e.to_string())?;
    s.sleep_end_of_track = armed;
    if armed {
        s.sleep_timer_ends_ms = None;
    }
    s.save(&state.settings_path).map_err(|e| e.to_string())?;
    let _ = app.emit("settings", s.clone());
    // Sync the player immediately: waiting for the next poller tick could
    // miss the boundary of a track ending right now.
    if let Ok(mut p) = state.player.lock() {
        p.set_pause_at_end(armed);
    }
    Ok(())
}

/// OS audio output device names for the settings picker.
#[tauri::command]
async fn list_outputs() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(audio::RodioOut::list_outputs)
        .await
        .map_err(|e| e.to_string())
}

/// Switch the output device live: swap the sink, persist the choice, and
/// re-open the current track so playback resumes where it was.
#[tauri::command]
async fn set_output_device(app: tauri::AppHandle, name: Option<String>) -> Result<(), String> {
    let generation = app
        .state::<AppState>()
        .output_generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    let updated = state_blocking(&app, move |state| {
        let _ops = state.output_ops.lock().map_err(|e| e.to_string())?;
        if generation
            < state
                .output_applied
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            // A newer switch already finished. This older worker must not
            // rewind playback and settings to the previous device.
            return Ok(None);
        }
        {
            // Hold the player lock across the whole swap: the poller can never
            // observe the empty stream and mistake it for a finished track.
            let mut player = state.player.lock().map_err(|e| e.to_string())?;
            if let Some(rodio) = &state.rodio {
                // Read the position from the old stream before it is dropped.
                let (pos, playing) = player.reopen_snapshot();
                rodio.set_device(name.as_deref())?;
                player.reopen_current(pos, playing)?;
            }
        }
        // Persist after playback is already safe — a save failure must not
        // strand the track on the new sink.
        let mut s = state.settings.lock().map_err(|e| e.to_string())?;
        s.audio_output = name;
        s.save(&state.settings_path).map_err(|e| e.to_string())?;
        state
            .output_applied
            .store(generation, std::sync::atomic::Ordering::SeqCst);
        Ok::<Option<Settings>, String>(Some(s.clone()))
    })
    .await?;
    if let Some(updated) = updated {
        let _ = app.emit("settings", updated);
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaletteOut {
    dominant: String,
    accents: Vec<String>,
}

fn palette_out(palette: &Palette) -> PaletteOut {
    PaletteOut {
        dominant: noctbeat_core::palette::to_hex(palette.dominant),
        accents: palette
            .accents
            .iter()
            .map(|c| noctbeat_core::palette::to_hex(*c))
            .collect(),
    }
}

/// Receivers clone cheaply while the sender stays private to the leader. If
/// the leader is cancelled, dropping its sender closes the channel so waiters
/// fall back instead of mistaking the initial pending value for cancellation.
struct PaletteJob {
    result: tokio::sync::watch::Receiver<Option<Result<Palette, String>>>,
}

/// Removes an abandoned keyed job if the leader future is cancelled before
/// publishing. Without this, a closed/reloaded webview could leave a job
/// that later callers wait on forever.
struct JobCleanup<'a, T> {
    jobs: &'a Mutex<std::collections::HashMap<String, std::sync::Arc<T>>>,
    key: String,
}

impl<T> Drop for JobCleanup<'_, T> {
    fn drop(&mut self) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.remove(&self.key);
        }
    }
}

fn cacheable_palette_url(url: &str) -> bool {
    // MPRIS and other external players can reuse a file:// path after replacing
    // its image. Noctbeat's own embedded-artwork cache uses bare content-derived
    // paths instead, so those keys change whenever the image bytes change.
    !url.starts_with("file://")
}

async fn extract_palette_for_url(url: String) -> Result<Palette, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = fetch_artwork(&url)?;
        extract_palette_bytes(bytes.as_slice()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// First-time palette extraction is fan-in: player, HUD and desktop lyrics
/// often ask for the same new cover in the same instant. The first caller
/// performs the one fetch/decode/k-means; simultaneous callers watch its
/// keyed result channel instead of duplicating network and CPU work.
async fn deduped_palette(state: &AppState, artwork_url: String) -> Result<Palette, String> {
    let (job, result_tx) = {
        let mut jobs = state.palette_jobs.lock().map_err(|e| e.to_string())?;
        if let Some(existing) = jobs.get(&artwork_url) {
            (existing.clone(), None)
        } else {
            let (tx, rx) = tokio::sync::watch::channel(None);
            let job = std::sync::Arc::new(PaletteJob { result: rx });
            jobs.insert(artwork_url.clone(), job.clone());
            (job, Some(tx))
        }
    };

    let Some(result_tx) = result_tx else {
        let mut rx = job.result.clone();
        loop {
            if let Some(result) = rx.borrow().clone() {
                return result;
            }
            if rx.changed().await.is_err() {
                // The leader was cancelled before publishing. Rarely
                // duplicating is safer than failing or waiting forever.
                if let Some(result) = rx.borrow().clone() {
                    return result;
                }
                return extract_palette_for_url(artwork_url).await;
            }
        }
    };

    let _cleanup = JobCleanup {
        jobs: &state.palette_jobs,
        key: artwork_url.clone(),
    };
    let result = extract_palette_for_url(artwork_url.clone()).await;
    if let Ok(palette) = result.as_ref() {
        state
            .palette_cache
            .lock()
            .map_err(|e| e.to_string())?
            .insert(artwork_url.clone(), palette.clone());
    }
    let _ = result_tx.send(Some(result.clone()));
    result
}

#[tauri::command]
async fn get_palette(
    state: State<'_, AppState>,
    artwork_url: String,
) -> Result<PaletteOut, String> {
    let cacheable = cacheable_palette_url(&artwork_url);
    if cacheable {
        if let Some(palette) = state
            .palette_cache
            .lock()
            .map_err(|e| e.to_string())?
            .get(&artwork_url)
        {
            return Ok(palette_out(&palette));
        }
        return deduped_palette(&state, artwork_url)
            .await
            .map(|palette| palette_out(&palette));
    }

    // file:// artwork may be replaced in place by external players, so it
    // deliberately remains uncached and undeduplicated.
    extract_palette_for_url(artwork_url)
        .await
        .map(|palette| palette_out(&palette))
}

type ArtworkBytes = std::sync::Arc<Vec<u8>>;
type ArtworkFetchResult = Result<ArtworkBytes, String>;

const ARTWORK_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;

struct ArtworkCacheEntry {
    bytes: ArtworkBytes,
    touched: u64,
}

struct ArtworkBytesCache {
    entries: std::collections::HashMap<String, ArtworkCacheEntry>,
    jobs: std::collections::HashMap<String, std::sync::Arc<ArtworkJob>>,
    total_bytes: usize,
    next_touch: u64,
}

impl ArtworkBytesCache {
    fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            jobs: std::collections::HashMap::new(),
            total_bytes: 0,
            next_touch: 0,
        }
    }

    fn get(&mut self, url: &str) -> Option<ArtworkBytes> {
        self.next_touch += 1;
        let touched = self.next_touch;
        let entry = self.entries.get_mut(url)?;
        entry.touched = touched;
        Some(entry.bytes.clone())
    }

    fn insert(&mut self, url: String, bytes: ArtworkBytes) {
        let size = bytes.len();
        if size > ARTWORK_CACHE_MAX_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(&url) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
        }
        while self.total_bytes + size > ARTWORK_CACHE_MAX_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
            }
        }
        self.next_touch += 1;
        let touched = self.next_touch;
        self.total_bytes += size;
        self.entries
            .insert(url, ArtworkCacheEntry { bytes, touched });
    }
}

/// Blocking fan-in for one artwork URL. Palette extraction and the tray icon
/// worker are both blocking threads, so a mutex+condvar is simpler and safer
/// than trying to share an async channel across runtimes.
struct ArtworkJob {
    result: Mutex<Option<ArtworkFetchResult>>,
    ready: std::sync::Condvar,
}

impl ArtworkJob {
    fn new() -> Self {
        Self {
            result: Mutex::new(None),
            ready: std::sync::Condvar::new(),
        }
    }
}

static ARTWORK_CACHE: std::sync::LazyLock<Mutex<ArtworkBytesCache>> =
    std::sync::LazyLock::new(|| Mutex::new(ArtworkBytesCache::new()));

/// Publishes an error if the leader panics or otherwise exits before
/// completing; without this, followers would sleep on the condvar forever.
struct ArtworkJobCleanup {
    key: String,
    job: std::sync::Arc<ArtworkJob>,
}

impl Drop for ArtworkJobCleanup {
    fn drop(&mut self) {
        ARTWORK_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .jobs
            .remove(&self.key);
        let mut result = self
            .job
            .result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if result.is_none() {
            *result = Some(Err("artwork fetch did not complete".into()));
        }
        self.job.ready.notify_all();
    }
}

fn cacheable_artwork_url(url: &str) -> bool {
    // Same rule as palettes: external players may replace file:// art in
    // place, while Noctbeat's bare cache paths are content-derived.
    !url.starts_with("file://")
}

fn fetch_artwork_uncached(url: &str) -> ArtworkFetchResult {
    if url.is_empty() {
        return Err("no artwork".into());
    }
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path)
            .map(std::sync::Arc::new)
            .map_err(|e| e.to_string());
    }
    {
        // Bare absolute path (embedded artwork cache) — not a URL.
        let p = std::path::Path::new(url);
        if p.is_absolute() && p.exists() {
            return std::fs::read(p)
                .map(std::sync::Arc::new)
                .map_err(|e| e.to_string());
        }
    }
    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| e.to_string())?
        .into_reader();
    use std::io::Read;
    let mut body = Vec::new();
    resp.take(4 * 1024 * 1024)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    Ok(std::sync::Arc::new(body))
}

fn wait_for_artwork_job(job: &ArtworkJob) -> ArtworkFetchResult {
    let mut result = job
        .result
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        if let Some(result) = result.clone() {
            return result;
        }
        result = job
            .ready
            .wait(result)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

fn fetch_artwork(url: &str) -> ArtworkFetchResult {
    if !cacheable_artwork_url(url) {
        return fetch_artwork_uncached(url);
    }
    let (job, leader) = {
        let mut cache = ARTWORK_CACHE.lock().map_err(|e| e.to_string())?;
        if let Some(bytes) = cache.get(url) {
            return Ok(bytes);
        }
        if let Some(existing) = cache.jobs.get(url) {
            (existing.clone(), false)
        } else {
            let job = std::sync::Arc::new(ArtworkJob::new());
            cache.jobs.insert(url.to_string(), job.clone());
            (job, true)
        }
    };

    if !leader {
        return wait_for_artwork_job(&job);
    }

    let _cleanup = ArtworkJobCleanup {
        key: url.to_string(),
        job: job.clone(),
    };
    let result = fetch_artwork_uncached(url);
    if let Ok(bytes) = result.as_ref() {
        if let Ok(mut cache) = ARTWORK_CACHE.lock() {
            cache.insert(url.to_string(), bytes.clone());
        }
    }
    *job.result
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result.clone());
    job.ready.notify_all();
    result
}

type LyricsResult = Result<Option<Vec<LrcLine>>, String>;

/// Same cancellation-safe fan-in shape as palette jobs, keyed by track id:
/// player and desktop-lyrics windows usually request a new track together.
struct LyricsJob {
    result: tokio::sync::watch::Receiver<Option<LyricsResult>>,
}

async fn fetch_lyrics_for_track(track: Track, disk_cache: LyricsCache) -> LyricsResult {
    tauri::async_runtime::spawn_blocking(move || {
        let client = LrclibClient::new();
        client
            .fetch_cached(&track, &disk_cache)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn deduped_lyrics(state: &AppState, track: Track, disk_cache: LyricsCache) -> LyricsResult {
    let key = track.id.clone();
    let (job, result_tx) = {
        let mut jobs = state.lyrics_jobs.lock().map_err(|e| e.to_string())?;
        if let Some(existing) = jobs.get(&key) {
            (existing.clone(), None)
        } else {
            let (tx, rx) = tokio::sync::watch::channel(None);
            let job = std::sync::Arc::new(LyricsJob { result: rx });
            jobs.insert(key.clone(), job.clone());
            (job, Some(tx))
        }
    };

    let Some(result_tx) = result_tx else {
        let mut rx = job.result.clone();
        loop {
            if let Some(result) = rx.borrow().clone() {
                return result;
            }
            if rx.changed().await.is_err() {
                if let Some(result) = rx.borrow().clone() {
                    return result;
                }
                return fetch_lyrics_for_track(track, disk_cache).await;
            }
        }
    };

    let _cleanup = JobCleanup {
        jobs: &state.lyrics_jobs,
        key: key.clone(),
    };
    let result = fetch_lyrics_for_track(track, disk_cache).await;
    // `Ok(None)` must clear the prior track's in-memory entry. Otherwise a
    // later replay bypasses the disk cache's TTL and can retain expired lyrics.
    if let Ok(lines) = result.as_ref() {
        *state.lyrics.lock().map_err(|e| e.to_string())? =
            lines.clone().map(|lines| (key.clone(), lines));
    }
    let _ = result_tx.send(Some(result.clone()));
    result
}

#[tauri::command]
async fn get_lyrics(app: tauri::AppHandle) -> Result<Option<Vec<LrcLine>>, String> {
    // OS/backend playback probes can block on subprocesses or IPC; keep them
    // off the async runtime just like the explicit now-playing command.
    let np = state_blocking(&app, |state| Ok(poll_np(state))).await?;
    let Some(track) = np.track else {
        return Ok(None);
    };
    let state = app.state::<AppState>();
    {
        let cache = state.lyrics.lock().map_err(|e| e.to_string())?;
        if let Some((id, lines)) = cache.as_ref() {
            if *id == track.id {
                return Ok(Some(lines.clone()));
            }
        }
    }
    deduped_lyrics(state.inner(), track, state.lyrics_cache.clone()).await
}

#[tauri::command]
fn get_lyrics_index(state: State<AppState>, position_ms: u64) -> Result<Option<usize>, String> {
    let cache = state.lyrics.lock().map_err(|e| e.to_string())?;
    Ok(cache
        .as_ref()
        .and_then(|(_, lines)| active_line(lines, position_ms)))
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<Settings, String> {
    Ok(state.settings.lock().map_err(|e| e.to_string())?.clone())
}

/// macOS vibrancy: "see-through background" blurs the real desktop
/// behind the window (Apple glass), not just transparent pixels.
#[cfg(target_os = "macos")]
fn sync_vibrancy(app: &tauri::AppHandle, transparent: bool) {
    use window_vibrancy::{
        apply_vibrancy, clear_vibrancy, NSVisualEffectMaterial, NSVisualEffectState,
    };
    if let Some(win) = app.get_webview_window("player") {
        if transparent {
            let _ = apply_vibrancy(
                &win,
                NSVisualEffectMaterial::HudWindow,
                Some(NSVisualEffectState::Active),
                None,
            );
        } else {
            let _ = clear_vibrancy(&win);
        }
    }
}
#[cfg(not(target_os = "macos"))]
fn sync_vibrancy(_app: &tauri::AppHandle, _transparent: bool) {}

fn apply_settings_with_mode<F>(
    app: tauri::AppHandle,
    preserve_command_owned: bool,
    defer_disk_write: bool,
    build: F,
) -> Result<(), String>
where
    F: FnOnce(&Settings) -> Result<Settings, String>,
{
    let state = app.state::<AppState>();
    let incoming: Settings;
    let bg_changed;
    let music_dir_changed;
    {
        let mut guard = state.settings.lock().map_err(|e| e.to_string())?;
        let mut next = build(&guard)?;
        if preserve_command_owned {
            preserve_command_owned_settings(&mut next, &guard);
        } else {
            // Portable backups intentionally restore user preferences like
            // EQ/FX, but machine-local and transient state is preserved
            // atomically here rather than copied through a stale snapshot.
            preserve_machine_settings(&mut next, &guard);
        }
        bg_changed = guard.transparent_bg != next.transparent_bg;
        music_dir_changed = guard.music_dir != next.music_dir;
        if defer_disk_write {
            /* Continuous controls (opacity/crossfade sliders) apply in memory
            immediately but would otherwise rewrite settings.json for every
            pointer movement. The poller persists them after a 300ms quiet
            period and the exit handler force-flushes any remainder. */
            defer_settings_save(&state);
        } else {
            next.save(&state.settings_path).map_err(|e| e.to_string())?;
        }
        *guard = next.clone();
        incoming = next;
    }
    if music_dir_changed {
        // The library watch keys off the configured folder; moving it must
        // rewatch rather than keep listening to the old tree, and clearing
        // it must stop the watch entirely.
        library_watch::sync(&app);
    }
    sync_hud_window(&app, &incoming);
    sync_desk_lyrics_window(&app, &incoming);
    // apply_vibrancy stacks an NSVisualEffectView per call — only touch the
    // window when the flag actually flipped.
    if bg_changed {
        sync_vibrancy(&app, incoming.transparent_bg);
    }
    state
        .player
        .lock()
        .map_err(|e| e.to_string())?
        .set_crossfade_ms(incoming.crossfade_ms);
    if let Some(rodio) = &state.rodio {
        rodio.eq().set(&incoming.eq_bands);
        rodio.fx().set(&incoming.sound_fx);
    }
    // Privacy must take effect synchronously with the settings write; waiting
    // for the next playback poll could flush the discarded listen on exit.
    if let Ok(mut tracker) = state.listen.lock() {
        tracker.set_private(incoming.private_session);
    }
    let _ = app.emit("settings", incoming);
    Ok(())
}

fn apply_settings(
    app: tauri::AppHandle,
    settings: Settings,
    preserve_command_owned: bool,
) -> Result<(), String> {
    apply_settings_with_mode(app, preserve_command_owned, false, |_| Ok(settings))
}

/// Apply only the preference keys a webview intentionally changed. Merging
/// happens under the settings mutex, so concurrent saves cannot resurrect
/// stale values the way whole-object snapshots can.
#[tauri::command]
fn patch_settings(app: tauri::AppHandle, patch: serde_json::Value) -> Result<(), String> {
    /* Frontend batching can merge a continuous slider movement with a discrete
    toggle. Only a patch consisting solely of continuous keys may defer:
    mixed patches keep the discrete caller's synchronous save/error behavior. */
    let continuous = continuous_settings_patch(&patch);
    apply_settings_with_mode(app, true, continuous, |current| {
        merge_settings_patch(current, &patch)
    })
}

#[tauri::command]
fn set_hud_pinned(app: tauri::AppHandle, pinned: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    {
        let mut s = state.settings.lock().map_err(|e| e.to_string())?;
        s.hud_always_on_top = pinned;
        s.save(&state.settings_path).map_err(|e| e.to_string())?;
        let _ = app.emit("settings", s.clone());
    }
    if let Some(win) = app.get_webview_window("hud") {
        win.set_always_on_top(pinned).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Begin an OS-native drag of the lyrics overlay (called on mousedown).
#[tauri::command]
fn desk_lyrics_start_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("desklyrics") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Begin an OS-native drag of the HUD window (called on mousedown in the pill).
#[tauri::command]
fn hud_start_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("hud") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Begin an OS-native drag of the main player window (mousedown on empty
/// glass areas — the window is borderless so there's no titlebar).
#[tauri::command]
fn player_start_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("player") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Bring the full player window forward (HUD expand button / tray Open).
/// The player and the HUD never coexist: showing the player turns the
/// HUD off (the settings flag is updated so nothing resurrects it).
fn show_player_inner(app: &tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    {
        let mut s = state.settings.lock().map_err(|e| e.to_string())?;
        if s.hud_enabled && !state.demo {
            s.hud_enabled = false;
            s.save(&state.settings_path).map_err(|e| e.to_string())?;
            let _ = app.emit("settings", s.clone());
        }
        sync_hud_window(app, &s);
    }
    if let Some(win) = app.get_webview_window("player") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
fn show_player(app: tauri::AppHandle) -> Result<(), String> {
    show_player_inner(&app)
}

/// iBaila-style "wallpaper" mode: fullscreen the player window so karaoke
/// and the visualizer take over the screen. Returns the new state.
#[tauri::command]
fn toggle_fullscreen(app: tauri::AppHandle) -> Result<bool, String> {
    let win = app.get_webview_window("player").ok_or("no player window")?;
    let on = !win.is_fullscreen().map_err(|e| e.to_string())?;
    win.set_fullscreen(on).map_err(|e| e.to_string())?;
    let _ = app.emit("fullscreen", on);
    Ok(on)
}

/// Whether the player window is currently fullscreen — the UI keeps its
/// route in sync with the real OS state (Esc / green button included).
#[tauri::command]
fn window_is_fullscreen(app: tauri::AppHandle) -> Result<bool, String> {
    let win = app.get_webview_window("player").ok_or("no player window")?;
    win.is_fullscreen().map_err(|e| e.to_string())
}

/// Mark whether the spectrum visualizer is mounted. There is one visualizer
/// route in the player webview; leaving it disables the expensive band filters.
#[tauri::command]
fn set_visualizer_active(app: tauri::AppHandle, state: State<'_, AppState>, active: bool) {
    state
        .visualizer_active
        .store(active, std::sync::atomic::Ordering::SeqCst);
    if active {
        // The poller suppresses spectrum events while no visualizer is open;
        // send the latest snapshot so reopening does not wait for a visible
        // change before bars catch up with the current track.
        let energy = *state.last_energy.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app.emit("energy", energy);
        *state
            .last_energy_emitted
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(energy);
    }
}

#[tauri::command]
async fn get_license_state(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<LicenseState, String> {
    let path = state.license_path.clone();
    let snapshot_path = path.clone();
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        let http = UreqHttp;
        LicenseClient::new(&http, snapshot_path).startup_state()
    })
    .await
    .map_err(|e| e.to_string())?;

    // Return the optimistic snapshot immediately, then make the vendor
    // authoritative in the background. HUD/desktop-lyrics windows all receive
    // the emitted result, so a tampered or revoked cache cannot survive an
    // online startup merely because the first paint was fast.
    if !matches!(snapshot, LicenseState::Unlicensed) {
        let refreshing = state.license_refreshing.clone();
        let license_ops = state.license_ops.clone();
        if !refreshing.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let refreshed = tauri::async_runtime::spawn_blocking(move || {
                    let _guard = license_ops.lock().unwrap_or_else(|e| e.into_inner());
                    let http = UreqHttp;
                    LicenseClient::new(&http, path).refresh()
                })
                .await;
                if let Ok(out) = refreshed {
                    let _ = app_handle.emit("license", out);
                }
                refreshing.store(false, std::sync::atomic::Ordering::SeqCst);
            });
        }
    }

    Ok(snapshot)
}

#[tauri::command]
async fn activate_license(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    key: String,
) -> Result<LicenseState, String> {
    let path = state.license_path.clone();
    let license_ops = state.license_ops.clone();
    let out = tauri::async_runtime::spawn_blocking(move || {
        let _guard = license_ops.lock().unwrap_or_else(|e| e.into_inner());
        let http = UreqHttp;
        LicenseClient::new(&http, path).activate(&key)
    })
    .await
    .map_err(|e| e.to_string())?;
    // HUD and desktop lyrics are separate webviews: broadcast the new
    // tier or an already-open overlay keeps its cached free state.
    let _ = app.emit("license", out.clone());
    Ok(out)
}

#[tauri::command]
async fn deactivate_license(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<LicenseState, String> {
    let path = state.license_path.clone();
    let license_ops = state.license_ops.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = license_ops.lock().unwrap_or_else(|e| e.into_inner());
        let http = UreqHttp;
        LicenseClient::new(&http, path).deactivate()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("could not remove stored license: {e}"))?;
    let out = LicenseState::Unlicensed;
    let _ = app.emit("license", out.clone());
    Ok(out)
}

/// Open an external https:// URL in the system browser (e.g. the checkout
/// link). Refuses non-http schemes so the UI can't hand us `file:`/`shell:`.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("refusing non-http url".into());
    }
    open_in_system(&url)
}

/// Opens the bundled bridge folder for the requested browser family, ready
/// for "Load unpacked" / "Load Temporary Add-on". Firefox needs a Gecko
/// manifest, generated into the writable config dir from the bundled source.
#[tauri::command]
fn open_extension_folder(app: tauri::AppHandle, browser: Option<String>) -> Result<(), String> {
    let folder = bundled_extension_folder(&app)?;
    let folder = match browser.as_deref().unwrap_or("chromium") {
        "chromium" => folder,
        "firefox" => prepare_firefox_extension(&folder)?,
        other => return Err(format!("unsupported browser family: {other}")),
    };
    open_in_system(folder.to_str().ok_or("Invalid extension folder path")?)
}

fn bundled_extension_folder(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    // Resources declared as "../extension" bundle under "_up_/extension" in
    // packaged apps; dev and side-by-side layouts keep plain "extension".
    ["extension", "_up_/extension"]
        .iter()
        .filter_map(|dir| {
            app.path()
                .resolve(dir, tauri::path::BaseDirectory::Resource)
                .ok()
        })
        .find(|folder| folder.join("manifest.json").is_file())
        .ok_or("The bundled browser extension could not be found.".to_string())
}

fn prepare_firefox_extension(src: &Path) -> Result<PathBuf, String> {
    let dst = config_dir().join("bridge-firefox");
    if dst.exists() {
        std::fs::remove_dir_all(&dst)
            .map_err(|e| format!("could not refresh Firefox Bridge: {e}"))?;
    }
    copy_extension_dir(src, &dst)?;

    let manifest_path = dst.join("manifest.json");
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("could not read Firefox Bridge manifest: {e}"))?;
    let text = firefox_manifest_text(&text)?;
    std::fs::write(&manifest_path, text)
        .map_err(|e| format!("could not write Firefox Bridge manifest: {e}"))?;
    Ok(dst)
}

fn firefox_manifest_text(text: &str) -> Result<String, String> {
    let mut manifest: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| format!("could not parse Firefox Bridge manifest: {e}"))?;
    let obj = manifest
        .as_object_mut()
        .ok_or("Firefox Bridge manifest is not a JSON object".to_string())?;
    obj.insert(
        "background".into(),
        serde_json::json!({ "scripts": ["background.js"] }),
    );
    obj.insert(
        "browser_specific_settings".into(),
        serde_json::json!({
            "gecko": {
                "id": "bridge@noctbeat.app",
                "strict_min_version": "115.0",
                "data_collection_permissions": {
                    // The bridge reads current-track metadata on supported
                    // music sites and sends it only to the local app.
                    "required": ["websiteActivity"]
                }
            }
        }),
    );
    serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("could not serialize Firefox Bridge manifest: {e}"))
}

fn copy_extension_dir(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("could not create {}: {e}", dst.display()))?;
    for entry in
        std::fs::read_dir(src).map_err(|e| format!("could not read {}: {e}", src.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            copy_extension_dir(&from, &to)?;
        } else if kind.is_file() && entry.file_name() != "store-listing.md" {
            std::fs::copy(&from, &to)
                .map_err(|e| format!("could not copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

fn open_in_system(url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    match r {
        Ok(mut child) => {
            // Reap the launcher so exited helpers don't linger as zombies.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Floating HUD pill: borderless, transparent, draggable anywhere, optionally
/// pinned above other windows. Position persists via the Moved event.
/// Closing the player hides it rather than quitting — the tray or HUD can
/// reopen it. The exception is the HUD lifecycle itself: when a HUD window
/// exists, a player close IS the intended destruction, and preventing it
/// would keep the webview's memory alive exactly when it should free.
/// Keying off the live window rather than the preference keeps the check
/// correct under HUD suppression (demo mode) and any future gating.
fn register_player_close_handler(app: &tauri::AppHandle, player: &tauri::WebviewWindow) {
    let p2 = player.clone();
    let app2 = app.clone();
    player.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            let hud_active = app2.get_webview_window("hud").is_some();
            if !hud_active {
                api.prevent_close();
                let _ = p2.hide();
            }
        }
    });
}

/// Recreate the player window matching its `tauri.conf.json` definition.
/// The player is destroyed while the HUD owns the screen — a hidden
/// webview still holds its full memory footprint, and in mini-player
/// mode that is pure cost: playback, queue and settings live in the
/// backend, so a fresh webview rehydrates everything on creation.
fn ensure_player_window(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(win) = app.get_webview_window("player") {
        return Some(win);
    }
    let builder = tauri::WebviewWindowBuilder::new(
        app,
        "player",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Noctbeat")
    .inner_size(600.0, 520.0)
    .min_inner_size(300.0, 480.0)
    .resizable(true)
    .decorations(true)
    .transparent(true)
    .effects(
        tauri::window::EffectsBuilder::new()
            .effects(vec![
                tauri::window::Effect::Sidebar,
                tauri::window::Effect::Acrylic,
                tauri::window::Effect::Blur,
            ])
            .state(tauri::window::EffectState::Active)
            .radius(18.0)
            .build(),
    )
    .always_on_top(false)
    .skip_taskbar(false);
    #[cfg(target_os = "macos")]
    let builder = builder
        .hidden_title(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay);
    let win = builder.build().ok()?;
    register_player_close_handler(app, &win);
    if let Some(state) = app.try_state::<AppState>() {
        let transparent = state
            .settings
            .lock()
            .map(|s| s.transparent_bg)
            .unwrap_or(false);
        sync_vibrancy(app, transparent);
    }
    Some(win)
}

fn sync_hud_window(app: &tauri::AppHandle, settings: &Settings) {
    let hud_enabled =
        settings.hud_enabled && !app.try_state::<AppState>().map(|s| s.demo).unwrap_or(false);
    // HUD and player are exclusive surfaces, and exclusivity is enforced
    // by destruction, not hiding: whichever surface is inactive releases
    // its webview memory. Ordering invariant — the incoming surface is
    // created and shown before the outgoing one closes, so the app never
    // hits zero windows (which would quit it on Linux/Windows).
    if !hud_enabled {
        if let Some(player) = ensure_player_window(app) {
            let _ = player.show();
        }
        if let Some(hud) = app.get_webview_window("hud") {
            let _ = hud.close();
        }
        return;
    }
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.set_always_on_top(true);
        let _ = hud.show();
        if let Some(player) = app.get_webview_window("player") {
            let _ = player.close();
        }
        return;
    }
    let builder = tauri::WebviewWindowBuilder::new(
        app,
        "hud",
        tauri::WebviewUrl::App("index.html#/hud".into()),
    )
    .transparent(true)
    .decorations(false)
    .effects(
        tauri::window::EffectsBuilder::new()
            .effects(vec![
                tauri::window::Effect::HudWindow,
                tauri::window::Effect::Acrylic,
            ])
            .state(tauri::window::EffectState::Active)
            .radius(18.0)
            .build(),
    )
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(true)
    .min_inner_size(260.0, 140.0)
    .inner_size(340.0, 470.0);
    if let Ok(win) = builder.build() {
        // Moved reports physical pixels; restore them physically too, or a
        // scaled display would double-apply the scale factor.
        if let Some((x, y)) = settings.hud_position {
            let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        }
        let app2 = app.clone();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::Moved(pos) = event {
                let state = app2.state::<AppState>();
                if let Ok(mut pending) = state.hud_pos_pending.lock() {
                    *pending = Some(((pos.x, pos.y), std::time::Instant::now()));
                };
            }
        });
        // The HUD owns the screen now — the player releases its webview.
        if let Some(player) = app.get_webview_window("player") {
            let _ = player.close();
        }
    }
}

/// Floating desktop-lyrics overlay: same window recipe as the HUD —
/// borderless, transparent, draggable, pinned on top — showing the karaoke
/// line instead of transport controls.
fn sync_desk_lyrics_window(app: &tauri::AppHandle, settings: &Settings) {
    if let Some(win) = app.get_webview_window("desklyrics") {
        if !settings.desk_lyrics_enabled {
            let _ = win.close();
        }
        return;
    }
    if !settings.desk_lyrics_enabled {
        return;
    }
    let builder = tauri::WebviewWindowBuilder::new(
        app,
        "desklyrics",
        tauri::WebviewUrl::App("index.html#/desklyrics".into()),
    )
    .transparent(true)
    .decorations(false)
    .effects(
        tauri::window::EffectsBuilder::new()
            .effects(vec![
                tauri::window::Effect::HudWindow,
                tauri::window::Effect::Acrylic,
            ])
            .state(tauri::window::EffectState::Active)
            .radius(18.0)
            .build(),
    )
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .inner_size(720.0, 170.0);
    if let Ok(win) = builder.build() {
        if let Some((x, y)) = settings.desk_lyrics_position {
            let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        }
        let app2 = app.clone();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::Moved(pos) = event {
                let state = app2.state::<AppState>();
                if let Ok(mut pending) = state.desk_lyrics_pos_pending.lock() {
                    *pending = Some(((pos.x, pos.y), std::time::Instant::now()));
                };
            }
        });
    }
}

/// Persist a floating window's resting position once it stops moving for
/// 300ms — dragging must not write settings on every pixel.
fn flush_position(
    app: &tauri::AppHandle,
    pending: &Mutex<Option<((i32, i32), std::time::Instant)>>,
    read: impl Fn(&Settings) -> Option<(i32, i32)>,
    write: impl Fn(&mut Settings, (i32, i32)),
    force: bool,
) {
    let state = app.state::<AppState>();
    let pos = {
        let Ok(p) = pending.lock() else {
            return;
        };
        match *p {
            Some((pos, at)) if force || at.elapsed() > std::time::Duration::from_millis(300) => pos,
            _ => return,
        }
    };
    if let Ok(mut p) = pending.lock() {
        *p = None;
    }
    let Ok(mut s) = state.settings.lock() else {
        return;
    };
    if read(&s) == Some(pos) {
        return;
    }
    write(&mut s, pos);
    if s.save(&state.settings_path).is_ok() {
        let _ = app.emit("settings", s.clone());
    }
}

fn flush_hud_position(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    flush_position(
        app,
        &state.hud_pos_pending,
        |s| s.hud_position,
        |s, p| s.hud_position = Some(p),
        false,
    );
}

fn flush_desk_lyrics_position(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    flush_position(
        app,
        &state.desk_lyrics_pos_pending,
        |s| s.desk_lyrics_position,
        |s, p| s.desk_lyrics_position = Some(p),
        false,
    );
}

const TRAY_SIZE: u32 = 64;

/// Live tray icon state: decoded cover + accent + the inputs of the last
/// render, so `set_icon` only runs when the ring would visibly change.
#[derive(Default)]
struct TrayDyn {
    /// (artwork url, 64x64 cover-cropped pixels, dominant accent)
    art: Option<(String, image::RgbaImage, Rgb)>,
    /// Artwork url with a fetch already in flight.
    pending: Option<String>,
    /// Artwork url that failed to fetch or decode; not retried while the
    /// track stays the same, or a broken cover would re-download every tick.
    failed: Option<String>,
    last_bucket: u32,
    last_level: u8,
    last_playing: Option<bool>,
    last_art_url: String,
    last_had_art: bool,
    last_tip: String,
    using_live: bool,
}

/// iBaila-style live tray icon: the cover with an accent ring that fills
/// with progress and brightens on the beat. Artwork fetch+decode runs on a
/// side thread so an http fetch never stalls the poller.
fn update_tray(state: &AppState, np: &NowPlaying, energy: &EnergyUpdate) {
    let live = state
        .settings
        .lock()
        .map(|s| s.tray_live_icon)
        .unwrap_or(true);
    let Ok(tray_guard) = state.tray.lock() else {
        return;
    };
    let Some(tray) = tray_guard.as_ref() else {
        return;
    };
    let Ok(default_icon) = state.tray_default.lock().map(|d| d.clone()) else {
        return;
    };

    let playing = np.status == PlaybackStatus::Playing;
    let art_url = np
        .track
        .as_ref()
        .map(|t| t.artwork_url.clone())
        .unwrap_or_default();

    {
        let Ok(mut d) = state.tray_dyn.lock() else {
            return;
        };
        if !art_url.is_empty()
            && d.art.as_ref().map(|a| a.0 != art_url).unwrap_or(true)
            && d.pending.as_deref() != Some(art_url.as_str())
            && d.failed.as_deref() != Some(art_url.as_str())
        {
            d.pending = Some(art_url.clone());
            let dyn2 = state.tray_dyn.clone();
            let url = art_url.clone();
            std::thread::spawn(move || {
                let art = fetch_artwork(&url).ok().and_then(|bytes| {
                    let img = noctbeat_core::palette::decode_artwork(bytes.as_slice()).ok()?;
                    let accent = noctbeat_core::palette::extract_palette_image(&img).dominant;
                    let side = img.width().min(img.height());
                    let cropped = image::imageops::crop_imm(
                        &img.to_rgba8(),
                        (img.width() - side) / 2,
                        (img.height() - side) / 2,
                        side,
                        side,
                    )
                    .to_image();
                    let px = image::imageops::resize(
                        &cropped,
                        TRAY_SIZE,
                        TRAY_SIZE,
                        image::imageops::FilterType::Triangle,
                    );
                    Some((url.clone(), px, accent))
                });
                if let Ok(mut d) = dyn2.lock() {
                    if d.pending.as_deref() == Some(url.as_str()) {
                        d.pending = None;
                    }
                    match art {
                        Some(art) => d.art = Some(art),
                        None => d.failed = Some(url),
                    }
                }
            });
        }

        let tip = np
            .track
            .as_ref()
            .map(|t| {
                format!(
                    "{} — {} · {}",
                    noctbeat_core::branding::branding().short_name,
                    t.title,
                    t.artist
                )
            })
            .unwrap_or_else(|| noctbeat_core::branding::branding().short_name.clone());
        if tip != d.last_tip {
            let _ = tray.set_tooltip(Some(tip.as_str()));
            d.last_tip = tip;
        }

        if !live {
            if d.using_live || d.last_playing.is_none() {
                if let Some(icon) = default_icon {
                    let _ = tray.set_icon(Some(icon));
                }
                d.using_live = false;
                d.last_playing = None;
            }
            return;
        }

        let progress = np
            .track
            .as_ref()
            .filter(|t| t.duration_ms > 0)
            .map(|t| (np.position_ms as f32 / t.duration_ms as f32).clamp(0.0, 1.0))
            .unwrap_or(0.0);
        // Never paint the previous track's cover under the new track's
        // progress: art counts only while its url matches the live track.
        let art = d.art.as_ref().filter(|a| a.0 == art_url);
        let has_art = art.is_some();
        let level_q = (energy.level.clamp(0.0, 1.0) * 16.0) as u8;
        let bucket = (progress * 64.0) as u32;
        let changed = bucket != d.last_bucket
            || level_q != d.last_level
            || d.last_playing != Some(playing)
            || d.last_art_url != art_url
            || d.last_had_art != has_art;
        if !changed {
            return;
        }
        let icon = compose_tray_icon(art.map(|a| (&a.1, a.2)), progress, energy.level, playing);
        let _ = tray.set_icon(Some(icon));
        d.using_live = true;
        d.last_bucket = bucket;
        d.last_level = level_q;
        d.last_playing = Some(playing);
        d.last_art_url = art_url;
        d.last_had_art = has_art;
    }
}

/// 64x64 RGBA: circular cover inside a ring whose arc fills with playback
/// progress (top, clockwise) and whose lit section brightens with energy.
fn compose_tray_icon(
    art: Option<(&image::RgbaImage, Rgb)>,
    progress: f32,
    level: f32,
    playing: bool,
) -> tauri::image::Image<'static> {
    const S: u32 = TRAY_SIZE;
    let c = S as f32 / 2.0 - 0.5;
    let accent = art.map(|(_, a)| a).unwrap_or(Rgb(150, 120, 255));
    let art_alpha = if playing { 255 } else { 150 };
    let lit_alpha = if playing {
        (140.0 + level.clamp(0.0, 1.0) * 115.0) as u8
    } else {
        70
    };
    let mut buf = image::RgbaImage::new(S, S);
    for y in 0..S {
        for x in 0..S {
            let dx = x as f32 - c;
            let dy = y as f32 - c;
            let r = (dx * dx + dy * dy).sqrt();
            if r > 31.5 {
                continue;
            }
            if r >= 26.0 {
                let frac = ((dy.atan2(dx) + std::f32::consts::FRAC_PI_2) / std::f32::consts::TAU)
                    .rem_euclid(1.0);
                let a = if frac <= progress { lit_alpha } else { 60 };
                buf.put_pixel(x, y, image::Rgba([accent.0, accent.1, accent.2, a]));
            } else if let Some((img, _)) = art {
                let px = img.get_pixel(x, y);
                buf.put_pixel(x, y, image::Rgba([px[0], px[1], px[2], art_alpha]));
            } else {
                buf.put_pixel(x, y, image::Rgba([24, 24, 28, art_alpha]));
            }
        }
    }
    tauri::image::Image::new_owned(buf.into_raw(), S, S)
}

/// Synthetic energy for demo/fallback: tempo-synced pulses while playing,
/// with a rotating spectrum so the visualizer still reads as music.
fn synthetic_energy(np: &NowPlaying, prev: &EnergyUpdate) -> EnergyUpdate {
    match np.status {
        noctbeat_core::media::PlaybackStatus::Playing => {
            // 120 BPM pulse train.
            let beat = np.position_ms % 500 < 40;
            let level = if beat {
                (prev.level * 0.5 + 0.5).min(1.0)
            } else {
                (prev.level * 0.94).max(0.25)
            };
            // Deterministic rotating hump across bands, scaled by level.
            let center = (np.position_ms / 400 % 16) as f32;
            let bands = std::array::from_fn(|i| {
                let d = (i as f32 - center)
                    .abs()
                    .min(16.0 - (i as f32 - center).abs());
                (level * (1.0 - d / 7.0).max(0.08)).min(1.0)
            });
            EnergyUpdate {
                level,
                beat,
                bpm: Some(120.0),
                bands,
            }
        }
        _ => EnergyUpdate {
            level: prev.level * 0.9,
            beat: false,
            bpm: prev.bpm,
            bands: std::array::from_fn(|i| prev.bands[i] * 0.9),
        },
    }
}

// ---- Listen Along --------------------------------------------------------

/// A hosting session on either transport: LAN (`Host`) or WAN relay
/// (`RelayHost`). The status and publish paths are identical.
enum AnyHost {
    Lan(listen::Host),
    Wan(listen::RelayHost),
}

impl AnyHost {
    fn publish(&self, np: &NowPlaying) {
        match self {
            Self::Lan(h) => h.publish(np),
            Self::Wan(h) => h.publish(np),
        }
    }
    fn share_url(&self) -> Option<String> {
        match self {
            Self::Lan(h) => h.share_url(),
            Self::Wan(h) => h.share_url(),
        }
    }
    fn key(&self) -> String {
        match self {
            Self::Lan(h) => h.key.clone(),
            Self::Wan(h) => h.key.clone(),
        }
    }
    fn transport(&self) -> &'static str {
        match self {
            Self::Lan(_) => "lan",
            Self::Wan(_) => "web",
        }
    }
    fn name(&self) -> String {
        match self {
            Self::Lan(h) => h.name(),
            Self::Wan(h) => h.name(),
        }
    }
    fn peers(&self) -> usize {
        match self {
            Self::Lan(h) => h.peers(),
            Self::Wan(h) => h.peers(),
        }
    }
    fn peer_names(&self) -> Vec<String> {
        match self {
            Self::Lan(h) => h.peer_names(),
            Self::Wan(h) => h.peer_names(),
        }
    }
    fn last_error(&self) -> Option<String> {
        match self {
            Self::Lan(_) => None,
            Self::Wan(h) => h.last_error(),
        }
    }
    fn connection(&self) -> listen::ListenConnection {
        match self {
            Self::Lan(_) => listen::ListenConnection::Connected,
            Self::Wan(h) => h.connection(),
        }
    }
}

fn listen_status_of(state: &AppState) -> listen::ListenStatus {
    let mut st = listen::ListenStatus::default();
    if let Ok(h) = state.listen_host.lock() {
        if let Some(h) = h.as_ref() {
            st.hosting = true;
            st.host_addr = h.share_url();
            st.host_key = Some(h.key());
            st.host_transport = Some(h.transport().to_string());
            st.host_name = Some(h.name());
            st.peers = h.peers();
            st.peer_names = h.peer_names();
            st.connection = Some(h.connection());
            st.last_error = h.last_error();
        }
    }
    if let Ok(f) = state.listen_follower.lock() {
        if let Some(f) = f.as_ref() {
            st.following = Some(if f.addr.contains("://") {
                f.addr.clone()
            } else {
                format!("http://{}", f.addr)
            });
            st.host_name = f.host_name().or(st.host_name);
            st.peer_names = f.peer_names();
            st.connection = Some(f.connection());
            st.last_error = f.last_error();
        }
    }
    if let Ok(m) = state.listen_missing.lock() {
        st.missing_track = m.clone().map(|k| k.replace('|', " — "));
    }
    st
}

#[tauri::command]
fn listen_status(state: State<AppState>) -> listen::ListenStatus {
    listen_status_of(&state)
}

/// Normalize the optional name shared when hosting or joining. It is capped
/// in UTF-16 units, matching the browser input's maxLength: broadcast JSON
/// stays small and a pasted paragraph cannot break compact session UI.
fn clean_listen_name(name: String) -> Option<String> {
    listen::clean_listener_name(&name)
}

fn configured_listen_name(state: &State<AppState>) -> Option<String> {
    state
        .settings
        .lock()
        .ok()
        .and_then(|s| s.listen_name.clone())
        .and_then(clean_listen_name)
}

fn capture_listen_speed(state: &State<AppState>) {
    let current = state.player.lock().ok().map(|p| p.speed());
    if let (Ok(mut saved), Some(current)) = (state.listen_saved_speed.lock(), current) {
        if saved.is_none() {
            *saved = Some(current);
        }
    }
}

fn restore_listen_speed(state: &State<AppState>) {
    let saved = state
        .listen_saved_speed
        .lock()
        .ok()
        .and_then(|mut saved| saved.take());
    if let Some(speed) = saved {
        if let Ok(mut player) = state.player.lock() {
            player.set_speed(speed);
        }
    }
}

/// Start hosting: friends on the same network join the share address.
/// Hosting and following are mutually exclusive — a host plays, it doesn't
/// mirror someone else's.
#[tauri::command]
fn listen_host_start(
    state: State<AppState>,
    name: Option<String>,
    web: Option<bool>,
) -> Result<listen::ListenStatus, String> {
    let name = name
        .and_then(clean_listen_name)
        .or_else(|| configured_listen_name(&state))
        .unwrap_or_else(|| "Noctbeat host".into());
    let host = if web.unwrap_or(false) {
        let relay = std::env::var("NOCTBEAT_RELAY")
            .ok()
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| listen::DEFAULT_RELAY.to_string());
        AnyHost::Wan(
            listen::RelayHost::start(&relay, name)
                .ok_or_else(|| "could not start the web session (bad relay URL)".to_string())?,
        )
    } else {
        AnyHost::Lan(
            listen::Host::start_preferred(name)
                .ok_or_else(|| "could not start the session".to_string())?,
        )
    };
    restore_listen_speed(&state);
    *state.listen_host.lock().map_err(|e| e.to_string())? = Some(host);
    *state.listen_follower.lock().map_err(|e| e.to_string())? = None;
    *state.listen_missing.lock().map_err(|e| e.to_string())? = None;
    Ok(listen_status_of(&state))
}

#[tauri::command]
fn listen_host_stop(state: State<AppState>) -> listen::ListenStatus {
    if let Ok(mut h) = state.listen_host.lock() {
        *h = None;
    }
    listen_status_of(&state)
}

/// Join a host session by code, address (`ip`, `ip:port`) or the
/// `http(s)://…/<key>` share URL. Fails fast when unreachable or the key is wrong.
/// Async so the connect probe never blocks the IPC thread.
#[tauri::command]
async fn listen_join(
    state: State<'_, AppState>,
    addr: String,
) -> Result<listen::ListenStatus, String> {
    // Bare typeable codes belong to the same relay a custom host uses;
    // full URLs pass through unchanged.
    let addr = match listen::normalize_session_code(&addr) {
        Some(code) => {
            let relay = std::env::var("NOCTBEAT_RELAY")
                .ok()
                .filter(|r| !r.trim().is_empty())
                .unwrap_or_else(|| listen::DEFAULT_RELAY.to_string());
            format!("{}/{}", relay.trim_end_matches('/'), code)
        }
        None => addr,
    };
    let listener_name = configured_listen_name(&state);
    let f = tauri::async_runtime::spawn_blocking(move || {
        listen::Follower::join_with_name(&addr, listener_name.as_deref())
    })
    .await
    .map_err(|e| e.to_string())??;
    capture_listen_speed(&state);
    *state.listen_follower.lock().map_err(|e| e.to_string())? = Some(f);
    *state.listen_host.lock().map_err(|e| e.to_string())? = None;
    *state.listen_missing.lock().map_err(|e| e.to_string())? = None;
    *state.listen_scanning.lock().map_err(|e| e.to_string())? = None;
    Ok(listen_status_of(&state))
}

#[tauri::command]
fn listen_leave(state: State<AppState>) -> listen::ListenStatus {
    restore_listen_speed(&state);
    if let Ok(mut f) = state.listen_follower.lock() {
        *f = None;
    }
    if let Ok(mut m) = state.listen_missing.lock() {
        *m = None;
    }
    if let Ok(mut scanning) = state.listen_scanning.lock() {
        *scanning = None;
    }
    listen_status_of(&state)
}

fn converge_listen_index(
    player: &mut LocalPlayer,
    index: usize,
    current_track_id: &str,
    position_ms: u64,
    playing: bool,
    playback_rate: f32,
) {
    let previous_speed = player.speed();
    player.set_speed(playback_rate);
    let should_play = player
        .queue()
        .get(index)
        .map(|it| it.track.id != current_track_id)
        .unwrap_or(false);
    if should_play && player.play_index(index).is_err() {
        player.set_speed(previous_speed);
        return;
    }
    let _ = player.seek(position_ms);
    if !playing && player.status() == PlaybackStatus::Playing {
        let _ = player.control(Control::PlayPause);
    }
}

/// Follower convergence, run at ~1Hz from the poller: locate the host's
/// track in the local queue (then the library), seek on drift, mirror
/// play/pause.
fn apply_listen_sync(
    app: &tauri::AppHandle,
    state: &State<AppState>,
    local: &NowPlaying,
    local_active: bool,
) {
    let (bcast, lost) = state
        .listen_follower
        .lock()
        .ok()
        .and_then(|f| {
            f.as_ref()
                .map(|f| (f.latest(), f.connection() == listen::ListenConnection::Lost))
        })
        .unwrap_or((None, false));
    let Some(bcast) = bcast else {
        if lost {
            restore_listen_speed(state);
        }
        return;
    };
    let mirrored_rate = local_active
        .then(|| listen::mirrored_playback_rate(&bcast, Some(local)))
        .flatten();
    if let Some(host_speed) = mirrored_rate {
        capture_listen_speed(state);
        if let Ok(mut p) = state.player.lock() {
            if (p.speed() - host_speed).abs() > 0.001 {
                p.set_speed(host_speed);
            }
        }
    } else {
        restore_listen_speed(state);
    }
    match listen::sync_decision(&bcast, Some(local), listen::DRIFT_MS) {
        SyncAction::Nothing => {}
        SyncAction::Seek {
            position_ms,
            playing,
        } => {
            if let Ok(mut p) = state.player.lock() {
                // Stopped (queue ended on this track): reload it, then land
                // on the host position — a seek alone can't restart audio.
                if p.status() == PlaybackStatus::Stopped {
                    let i = p.current_index().unwrap_or(0);
                    let _ = p.play_index(i);
                }
                let _ = p.seek(position_ms);
                if playing && p.status() != PlaybackStatus::Playing {
                    let _ = p.control(Control::PlayPause);
                }
            }
        }
        SyncAction::Pause => {
            if let Ok(mut p) = state.player.lock() {
                if p.status() == PlaybackStatus::Playing {
                    let _ = p.control(Control::PlayPause);
                }
            }
        }
        SyncAction::Resume => {
            if let Ok(mut p) = state.player.lock() {
                match p.status() {
                    PlaybackStatus::Paused => {
                        let _ = p.control(Control::PlayPause);
                    }
                    PlaybackStatus::Stopped => {
                        let i = p.current_index().unwrap_or(0);
                        let _ = p.play_index(i);
                    }
                    _ => {}
                }
            }
        }
        SyncAction::FindTrack {
            title,
            artist,
            position_ms,
            playing,
        } => {
            let key = format!("{}|{}", title, artist);
            let want = (listen::norm(&title), listen::norm(&artist));
            let current_track_id = local
                .track
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_default();
            // The queue lookup is cheap and stays synchronous. A library scan
            // is neither cheap nor lock-free, so it must not run while holding
            // the player mutex nor on the playback poller thread.
            let idx = state.player.lock().ok().and_then(|player| {
                player.queue().iter().position(|it| {
                    listen::norm(&it.track.title) == want.0
                        && listen::norm(&it.track.artist) == want.1
                })
            });
            if let Some(i) = idx {
                capture_listen_speed(state);
                let playback_rate = sanitize_playback_rate(bcast.np.playback_rate);
                if let Ok(mut player) = state.player.lock() {
                    converge_listen_index(
                        &mut player,
                        i,
                        &current_track_id,
                        position_ms,
                        playing,
                        playback_rate,
                    );
                }
                if let Ok(mut m) = state.listen_missing.lock() {
                    if m.as_deref() == Some(key.as_str()) {
                        *m = None;
                    }
                }
            } else {
                let already = state
                    .listen_missing
                    .lock()
                    .map(|m| m.as_deref() == Some(key.as_str()))
                    .unwrap_or(false);
                let scan_busy = state
                    .listen_scanning
                    .lock()
                    .map(|scanning| scanning.is_some())
                    .unwrap_or(false);
                if !already && !scan_busy {
                    if let Ok(mut scanning) = state.listen_scanning.lock() {
                        *scanning = Some(key.clone());
                    }
                    let scan_app = app.clone();
                    let scan_key = key.clone();
                    let scan_playback_rate = sanitize_playback_rate(bcast.np.playback_rate);
                    tauri::async_runtime::spawn_blocking(move || {
                        let state = scan_app.state::<AppState>();
                        let st = state.inner();
                        // One scan per unmatched track: the match is then
                        // enqueued so the follower's queue stays intact.
                        let item = resolve_music_dir(st, None)
                            .ok()
                            .map(|d| scan_library_cached(st, &d))
                            .unwrap_or_default()
                            .into_iter()
                            .find(|it| {
                                listen::norm(&it.track.title) == want.0
                                    && listen::norm(&it.track.artist) == want.1
                            });
                        let latest = st
                            .listen_follower
                            .lock()
                            .ok()
                            .and_then(|f| f.as_ref().and_then(|f| f.latest()));
                        let still_wanted = latest
                            .as_ref()
                            .and_then(|b| b.np.track.as_ref())
                            .is_some_and(|t| {
                                listen::norm(&t.title) == want.0
                                    && listen::norm(&t.artist) == want.1
                            });
                        let live_position_ms = latest
                            .as_ref()
                            .map(|b| b.position_ms())
                            .unwrap_or(position_ms);
                        let live_playing = latest
                            .as_ref()
                            .map(|b| b.np.status == PlaybackStatus::Playing)
                            .unwrap_or(playing);
                        let live_playback_rate = latest
                            .as_ref()
                            .map(|b| sanitize_playback_rate(b.np.playback_rate))
                            .unwrap_or(scan_playback_rate);
                        let mut added = false;
                        match item {
                            Some(it) if still_wanted => {
                                capture_listen_speed(&state);
                                if let Ok(mut player) = st.player.lock() {
                                    let existing = player.queue().iter().position(|q| {
                                        listen::norm(&q.track.title) == want.0
                                            && listen::norm(&q.track.artist) == want.1
                                    });
                                    let i = match existing {
                                        Some(i) => i,
                                        None => {
                                            player.add(it);
                                            added = true;
                                            player.queue().len() - 1
                                        }
                                    };
                                    // Re-read the current local item under the
                                    // same lock: the scan can take seconds, so
                                    // the poller's original snapshot is stale.
                                    let current_id = player
                                        .current_index()
                                        .and_then(|current| player.queue().get(current))
                                        .map(|it| it.track.id.clone())
                                        .unwrap_or_default();
                                    converge_listen_index(
                                        &mut player,
                                        i,
                                        &current_id,
                                        live_position_ms,
                                        live_playing,
                                        live_playback_rate,
                                    );
                                    if let Ok(mut m) = st.listen_missing.lock() {
                                        if m.as_deref() == Some(scan_key.as_str()) {
                                            *m = None;
                                        }
                                    }
                                }
                            }
                            Some(_) => {
                                // The host moved on while the scan ran. Do not
                                // overwrite newer sync state with stale work.
                            }
                            None => {
                                if still_wanted {
                                    if let Ok(mut m) = st.listen_missing.lock() {
                                        *m = Some(scan_key.clone());
                                    }
                                    let _ = scan_app.emit("listen", &listen_status_of(st));
                                }
                            }
                        }
                        if let Ok(mut scanning) = st.listen_scanning.lock() {
                            if scanning.as_deref() == Some(scan_key.as_str()) {
                                *scanning = None;
                            }
                        }
                        if added {
                            emit_queue(&scan_app, st);
                        }
                    });
                }
            }
        }
    }
}

#[derive(Debug, PartialEq)]
struct NowPlayingEmitKey {
    track: Option<Track>,
    status: PlaybackStatus,
    position_ms: u64,
    playback_rate: f32,
    progressing: bool,
    source: String,
}

fn now_playing_emit_key(np: &NowPlaying) -> NowPlayingEmitKey {
    NowPlayingEmitKey {
        track: np.track.clone(),
        status: np.status,
        position_ms: np.position_ms,
        playback_rate: np.playback_rate,
        progressing: np.progressing,
        source: np.source.clone(),
    }
}

fn energy_settled(energy: &EnergyUpdate) -> bool {
    const REST_EPSILON: f32 = 0.001;
    !energy.beat
        && energy.level <= REST_EPSILON
        && energy.bands.iter().all(|band| *band <= REST_EPSILON)
}

fn energy_equivalent(a: &EnergyUpdate, b: &EnergyUpdate) -> bool {
    const EPSILON: f32 = 0.002;
    let bpm_close = match (a.bpm, b.bpm) {
        (Some(x), Some(y)) => (x - y).abs() <= EPSILON,
        (None, None) => true,
        _ => false,
    };
    a.beat == b.beat
        && (a.level - b.level).abs() <= EPSILON
        && bpm_close
        && a.bands
            .iter()
            .zip(b.bands.iter())
            .all(|(x, y)| (x - y).abs() <= EPSILON)
}

fn discord_rpc_enabled(settings: &Settings) -> bool {
    settings.discord_rpc && !settings.private_session
}

/// True when a browser/provider snapshot sits inside the preemptive
/// end-of-track window. Position zero is excluded: a just-started or
/// positionless track must never trigger the pause.
fn eot_preempt_due(np: &NowPlaying) -> bool {
    if np.status != PlaybackStatus::Playing || np.position_ms == 0 {
        return false;
    }
    let dur = np.track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
    dur > 0 && np.position_ms.saturating_add(EOT_PREEMPT_MS) >= dur
}

/// How early before a browser track's end the end-of-track timer pauses
/// preemptively. Large enough that a 200ms active poll always lands inside
/// the window even with extrapolation jitter; small enough that the paused
/// track is perceptibly over.
const EOT_PREEMPT_MS: u64 = 800;

fn spawn_poller(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut since_rediscovery_ms = 0u64;
        let mut since_ext_ms = 0u64;
        let mut since_session_ms = 0u64;
        let mut since_listen_sync_ms = 0u64;
        let mut since_listen_status_ms = 0u64;
        let mut wake_generation = 0u64;
        let mut wait_ms = POLL_ACTIVE_MS;
        let mut last_tick = std::time::Instant::now();
        let mut last_fs = false;
        let mut last_qidx: Option<usize> = None;
        let mut last_track_id: Option<String> = None;
        let mut last_np_emitted: Option<NowPlayingEmitKey> = None;
        let mut last_ext_emitted: Option<Option<ExtStatus>> = None;
        let mut last_volume_emitted: Option<u32> = None;
        loop {
            let state = app.state::<AppState>();
            wake_generation = state
                .poller_wake
                .wait_since(wake_generation, std::time::Duration::from_millis(wait_ms));
            // Real elapsed time: polling work (e.g. subprocess calls in
            // external sources) adds to the interval beyond the wait.
            let tick_ms = last_tick.elapsed().as_millis() as u64;
            last_tick = std::time::Instant::now();
            since_rediscovery_ms = since_rediscovery_ms.saturating_add(tick_ms);
            since_ext_ms = since_ext_ms.saturating_add(tick_ms);
            since_session_ms = since_session_ms.saturating_add(tick_ms);
            since_listen_sync_ms = since_listen_sync_ms.saturating_add(tick_ms);
            since_listen_status_ms = since_listen_status_ms.saturating_add(tick_ms);
            let rediscovery_due = since_rediscovery_ms >= 5_000;
            if rediscovery_due {
                since_rediscovery_ms = 0;
            }
            let (np, np_local) = {
                // Rediscovery is periodic, so arbitration only has to be
                // evaluated once every 5s here rather than on every tick.
                if !state.demo
                    && rediscovery_due
                    && !local_active(&state)
                    && state
                        .source
                        .lock()
                        .map(|s| s.name() == "null")
                        .unwrap_or(false)
                {
                    if let Ok(mut src) = state.source.lock() {
                        *src = noctbeat_core::media::platform_source();
                    }
                }
                poll_np_routed(&state)
            };
            // Browser-provider connection state is otherwise invisible to
            // webviews until they poll. Emit only actual changes once a
            // second so newly opened provider tabs appear without a fixed
            // frontend refresh loop.
            if since_ext_ms >= 1_000 {
                since_ext_ms = 0;
                let ext = state.source.lock().ok().and_then(|s| {
                    let providers = s.ext_providers();
                    s.ext_status().map(|(tabs, provider)| ExtStatus {
                        tabs,
                        provider,
                        providers,
                    })
                });
                if last_ext_emitted.as_ref() != Some(&ext) {
                    let _ = app.emit("ext-status", &ext);
                    last_ext_emitted = Some(ext);
                }
            }
            // Discord Rich Presence mirrors the same snapshot (no-op unless
            // a client id is configured and sharing is on). Private sessions
            // suppress this passive social broadcast as well as history.
            {
                let rpc_on = state
                    .settings
                    .lock()
                    .map(|s| discord_rpc_enabled(&s))
                    .unwrap_or(false);
                if let Ok(mut rpc) = state.discord.lock() {
                    rpc.update(&np, rpc_on);
                }
            }
            // Now Playing notification on track change while playing.
            {
                let cur_id = np.track.as_ref().map(|t| t.id.clone());
                if cur_id != last_track_id {
                    if np.status == PlaybackStatus::Playing {
                        if let Some(t) = np.track.as_ref() {
                            let notify = state
                                .settings
                                .lock()
                                .map(|s| s.notify_track_change)
                                .unwrap_or(false);
                            if notify {
                                use tauri_plugin_notification::NotificationExt;
                                let _ = app
                                    .notification()
                                    .builder()
                                    .title(&t.title)
                                    .body(&t.artist)
                                    .show();
                            }
                        }
                    }
                    last_track_id = cur_id;
                }
            }
            // Persist the local queue + position ~every 5s so the next
            // launch can offer Continue Playing (final flush on Exit).
            if since_session_ms >= 5_000 {
                since_session_ms = 0;
                write_session(&state);
            }
            // Sleep timer: pause whatever is playing when the deadline hits.
            {
                let ends = state
                    .settings
                    .lock()
                    .ok()
                    .and_then(|s| s.sleep_timer_ends_ms);
                if ends.is_some_and(|t| now_ms() >= t) {
                    if np_local {
                        if let Ok(mut p) = state.player.lock() {
                            if p.status() == PlaybackStatus::Playing {
                                let _ = p.control(Control::PlayPause);
                            }
                        }
                    } else if np.status == PlaybackStatus::Playing {
                        if let Ok(mut s) = state.source.lock() {
                            // np is a stale sample: re-poll so an external
                            // pause in between isn't toggled back to playing.
                            let still_playing = s
                                .poll_uncached()
                                .map(|fresh| fresh.status)
                                .unwrap_or(PlaybackStatus::Stopped);
                            if still_playing == PlaybackStatus::Playing {
                                let _ = s.control(Control::PlayPause);
                            }
                        }
                    }
                    if let Ok(mut s) = state.settings.lock() {
                        // A timer re-armed between the read above and this
                        // lock must survive: only clear a deadline that
                        // actually fired.
                        if s.sleep_timer_ends_ms.is_some_and(|t| now_ms() >= t) {
                            s.sleep_timer_ends_ms = None;
                            let _ = s.save(&state.settings_path);
                            let _ = app.emit("settings", s.clone());
                        }
                    }
                }
            }
            // End-of-track sleep timer (local playback): the player
            // consumes its armed flag when a track finishes naturally and
            // pauses instead of advancing. Clear the persisted setting on
            // that one-shot fire, then keep the player flag in sync — the
            // order matters, or the sync below would instantly re-arm it.
            {
                let fired = state
                    .player
                    .lock()
                    .map(|mut p| p.take_end_pause_fired())
                    .unwrap_or(false);
                if fired {
                    if let Ok(mut s) = state.settings.lock() {
                        if s.sleep_end_of_track {
                            s.sleep_end_of_track = false;
                            let _ = s.save(&state.settings_path);
                            let _ = app.emit("settings", s.clone());
                        }
                    }
                }
                let armed = state
                    .settings
                    .lock()
                    .map(|s| s.sleep_end_of_track)
                    .unwrap_or(false);
                if let Ok(mut p) = state.player.lock() {
                    p.set_pause_at_end(armed);
                }
                // Browser/provider playback has no in-player finish path,
                // so the timer pauses preemptively inside the final seconds
                // of the track: the provider's media element never reaches
                // 'ended', which means its in-page autoplay never starts a
                // successor. (Reacting after the fact would race that
                // autoplay, and page scripts can forge media events anyway.)
                if armed && !np_local && eot_preempt_due(&np) {
                    if let Ok(mut src) = state.source.lock() {
                        // np is a stale sample: re-poll so a manual
                        // pause in between isn't toggled back on.
                        let still_playing = src
                            .poll_uncached()
                            .map(|fresh| fresh.status)
                            .unwrap_or(PlaybackStatus::Stopped);
                        if still_playing == PlaybackStatus::Playing {
                            let _ = src.control(Control::PlayPause);
                        }
                    }
                    if let Ok(mut s) = state.settings.lock() {
                        if s.sleep_end_of_track {
                            s.sleep_end_of_track = false;
                            let _ = s.save(&state.settings_path);
                            let _ = app.emit("settings", s.clone());
                        }
                    }
                }
            }
            // Listen Along: hosts publish the snapshot; followers converge
            // on the host's track/position ~once a second.
            {
                if let Ok(h) = state.listen_host.lock() {
                    if let Some(h) = h.as_ref() {
                        h.publish(&np);
                    }
                }
                if since_listen_sync_ms >= 1_000 {
                    since_listen_sync_ms = 0;
                    apply_listen_sync(&app, &state, &np, np_local);
                }
                if since_listen_status_ms >= 2_000 {
                    since_listen_status_ms = 0;
                    let st = listen_status_of(&state);
                    let fp = serde_json::to_string(&st).unwrap_or_default();
                    let mut e = state.listen_emitted.lock().unwrap();
                    if *e != fp {
                        *e = fp;
                        let _ = app.emit("listen", &st);
                    }
                }
            }
            let spectrum_active = state
                .visualizer_active
                .load(std::sync::atomic::Ordering::Relaxed);
            let energy = {
                let prev = *state.last_energy.lock().unwrap_or_else(|e| e.into_inner());
                let next = if state.demo {
                    synthetic_energy(&np, &prev)
                } else {
                    // Real PCM tap from the playback source; empty while
                    // nothing local plays so the UI rests honestly (OS-level
                    // loopback capture is still the roadmap item).
                    let (samples, rate) = state
                        .rodio
                        .as_ref()
                        .map(|r| r.tap_take())
                        .unwrap_or_default();
                    let mut det = match state.beat.lock() {
                        Ok(d) => d,
                        Err(_) => continue,
                    };
                    if rate != 0 && det.sample_rate() != rate {
                        *det = BeatDetector::new(rate);
                    }
                    if samples.is_empty() {
                        if energy_settled(&prev) {
                            // Once the release tail is visually zero there is
                            // nothing left to measure: feeding another silent
                            // window would only repeat 16 Goertzel analyses
                            // on every poll for the lifetime of pause.
                            prev
                        } else {
                            // Let the spectrum decay to rest instead of
                            // freezing while there is still visible energy.
                            det.push_with_spectrum(&[0.0f32; 1024], spectrum_active)
                        }
                    } else {
                        det.push_with_spectrum(&samples, spectrum_active)
                    }
                };
                *state.last_energy.lock().unwrap_or_else(|e| e.into_inner()) = next;
                next
            };
            if let Ok(mut t) = state.listen.lock() {
                let private = state
                    .settings
                    .lock()
                    .map(|s| s.private_session)
                    .unwrap_or(false);
                t.set_private(private);
                if t.update(&np, tick_ms, &state.history, &state.history_path) {
                    let _ = app.emit("history", true);
                }
            }
            // Playing snapshots keep their per-tick position stream, but a
            // paused/stopped source otherwise repeats the same payload five
            // times a second. Emit only meaningful changes so idle windows do
            // not deserialize and discard hundreds of duplicate events.
            let np_key = now_playing_emit_key(&np);
            if last_np_emitted.as_ref() != Some(&np_key) {
                let _ = app.emit("now-playing", &np);
                last_np_emitted = Some(np_key);
            }
            {
                let mut last_energy_emitted = state
                    .last_energy_emitted
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let energy_changed = match &*last_energy_emitted {
                    Some(last) => !energy_equivalent(last, &energy),
                    None => true,
                };
                if energy_changed && spectrum_active {
                    let _ = app.emit("energy", energy);
                    *last_energy_emitted = Some(energy);
                }
            }
            // Next/Prev and natural advance move the queue cursor without a
            // queue mutation: re-emit so panels keep the highlight current.
            let player_state = state
                .player
                .lock()
                .ok()
                .map(|p| (p.current_index(), p.volume()));
            let qidx = player_state.and_then(|(idx, _)| idx);
            if let Some((_, volume)) = player_state {
                let bits = volume.to_bits();
                if last_volume_emitted != Some(bits) {
                    last_volume_emitted = Some(bits);
                    let _ = app.emit("volume", volume);
                }
            }
            let fs_now = app
                .get_webview_window("player")
                .and_then(|w| w.is_fullscreen().ok())
                .unwrap_or(false);
            if fs_now != last_fs {
                last_fs = fs_now;
                let _ = app.emit("fullscreen", fs_now);
            }
            if qidx != last_qidx {
                last_qidx = qidx;
                emit_queue(&app, &state);
            }
            #[cfg(target_os = "linux")]
            if let Some(m) = state.mpris.get() {
                m.update(&np, np_local);
            }
            update_tray(&state, &np, &energy);
            flush_hud_position(&app);
            flush_desk_lyrics_position(&app);
            flush_deferred_settings_save(&app);
            wait_ms = poller_wait_ms(&np, &energy, poller_debounced_work_pending(&state));
        }
    });
}

pub fn run() {
    let demo = std::env::var("NOCTBEAT_DEMO").is_ok();
    let source: Box<dyn NowPlayingSource> = if demo {
        Box::new(DemoSource::new())
    } else {
        noctbeat_core::media::platform_source()
    };

    let dir = config_dir();
    let settings_path = dir.join("settings.json");
    let settings = Settings::load(&settings_path);
    // Tag reader drops embedded artwork here for the UI to file://.
    std::env::set_var("NOCTBEAT_ART_DIR", dir.join("art"));
    let rodio = audio::RodioOut::open_named(settings.audio_output.as_deref())
        .or_else(audio::RodioOut::open_default)
        .map(std::sync::Arc::new);
    let audio_out: std::sync::Arc<dyn noctbeat_core::player::AudioOut> = match rodio.clone() {
        Some(out) => out,
        None => std::sync::Arc::new(noctbeat_core::player::NullAudio::new()),
    };
    let settings_arc = std::sync::Arc::new(Mutex::new(settings.clone()));
    let mut local_player = LocalPlayer::new(audio_out);
    local_player.set_crossfade_ms(settings.crossfade_ms);
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = show_player_inner(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state != tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        return;
                    }
                    use tauri_plugin_global_shortcut::Code;
                    let cmd = match shortcut.key {
                        Code::MediaPlayPause => Control::PlayPause,
                        Code::MediaTrackNext | Code::MediaFastForward => Control::Next,
                        Code::MediaTrackPrevious | Code::MediaRewind => Control::Previous,
                        _ => return,
                    };
                    // Keep the hotkey thread free while the next file opens.
                    let app = app.clone();
                    std::thread::spawn(move || {
                        let state = app.state::<AppState>();
                        // While another app owns playback (Spotify, a
                        // browser) the OS already routes the media key
                        // to its session — forwarding it again through
                        // the source would toggle it twice, cancelling
                        // out. Hotkeys only drive our own player.
                        if local_active(&state) {
                            let _ = media_control_inner(&state, cmd);
                        }
                    });
                })
                .build(),
        )
        .manage(AppState {
            source: Mutex::new(source),
            player: Mutex::new(local_player),
            pending_seek: Mutex::new(None),
            pending_volume: Mutex::new(None),
            playlist_ops: Mutex::new(()),
            output_ops: Mutex::new(()),
            output_generation: std::sync::atomic::AtomicU64::new(0),
            output_applied: std::sync::atomic::AtomicU64::new(0),
            settings: settings_arc,
            playlist_backups: Mutex::new(std::collections::HashMap::new()),
            settings_path: settings_path.clone(),
            beat: Mutex::new(BeatDetector::new(48_000)),
            visualizer_active: std::sync::atomic::AtomicBool::new(false),
            last_energy_emitted: Mutex::new(None),
            last_energy: Mutex::new(EnergyUpdate {
                level: 0.0,
                beat: false,
                bpm: None,
                bands: [0.0; noctbeat_core::energy::BANDS],
            }),
            lyrics: Mutex::new(None),
            lyrics_cache: LyricsCache::new(
                dir.join("lyrics"),
                std::time::Duration::from_secs(7 * 24 * 3600),
            ),
            lyrics_jobs: Mutex::new(std::collections::HashMap::new()),
            palette_cache: Mutex::new(PaletteCache::default()),
            palette_jobs: Mutex::new(std::collections::HashMap::new()),
            license_path: dir.join("license.json"),
            license_refreshing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            license_ops: std::sync::Arc::new(Mutex::new(())),
            tag_cache: Mutex::new(noctbeat_core::library::TagCache::persistent(
                &dir.join("tag-cache.json"),
            )),
            history: Mutex::new(History::load(&dir.join("history.json"))),
            history_path: dir.join("history.json"),
            session_path: dir.join("session.json"),
            session_writer: Mutex::new(SessionWriter::default()),
            listen: Mutex::new(ListenTracker::default()),
            listen_host: Mutex::new(None),
            listen_follower: Mutex::new(None),
            listen_missing: Mutex::new(None),
            listen_scanning: Mutex::new(None),
            listen_saved_speed: Mutex::new(None),
            listen_emitted: Mutex::new(String::new()),
            hud_pos_pending: Mutex::new(None),
            desk_lyrics_pos_pending: Mutex::new(None),
            settings_save_pending: Mutex::new(None),
            rodio,
            discord: Mutex::new(discord::DiscordRpc::new(
                &noctbeat_core::branding::branding().discord_client_id,
            )),
            tray: Mutex::new(None),
            tray_default: Mutex::new(None),
            tray_dyn: std::sync::Arc::new(Mutex::new(TrayDyn::default())),
            poller_wake: PollerWake::default(),
            #[cfg(target_os = "linux")]
            mpris: std::sync::OnceLock::new(),
            demo,
        })
        .invoke_handler(tauri::generate_handler![
            get_now_playing,
            get_ext_status,
            system_accent,
            ext_play,
            ext_video,
            catalog_video,
            catalog_search,
            catalog_collection,
            media_control,
            get_palette,
            get_lyrics,
            get_lyrics_index,
            get_settings,
            patch_settings,
            get_license_state,
            activate_license,
            deactivate_license,
            open_url,
            open_extension_folder,
            set_hud_pinned,
            hud_start_drag,
            desk_lyrics_start_drag,
            player_start_drag,
            show_player,
            toggle_fullscreen,
            window_is_fullscreen,
            set_visualizer_active,
            seek,
            set_speed,
            set_volume,
            get_queue,
            play_queue_index,
            clear_queue,
            queue_remove,
            queue_move,
            enqueue_files,
            queue_line_up,
            queue_promote,
            set_shuffle,
            get_shuffle,
            set_repeat,
            get_repeat,
            get_volume,
            scan_library,
            library_tracks,
            play_items,
            list_outputs,
            set_output_device,
            set_eq,
            set_fx,
            export_theme,
            import_theme,
            export_settings,
            import_settings,
            set_sleep_timer,
            set_sleep_end_of_track,
            playlists_cmds::import_playlist,
            playlists_cmds::export_playlist,
            playlists_cmds::list_playlists,
            playlists_cmds::create_playlist,
            playlists_cmds::rename_playlist,
            playlists_cmds::delete_playlist,
            playlists_cmds::playlist_backup,
            playlists_cmds::playlist_restore_backup,
            playlists_cmds::playlist_tracks,
            playlists_cmds::playlist_remove_track,
            playlists_cmds::playlist_move_track,
            recent_plays,
            playlists_cmds::playlist_add_tracks,
            get_stats,
            get_artist_stats,
            get_wrapped,
            clear_history,
            storage_info,
            clear_storage,
            listen_status,
            listen_host_start,
            listen_host_stop,
            listen_join,
            listen_leave,
        ])
        .setup(move |app| {
            #[cfg(target_os = "linux")]
            {
                /* Session-bus autolaunch can block or fail in headless/minimal
                Linux sessions. MPRIS is optional desktop integration, so it
                must never hold the webview/startup critical path; demo mode
                does not need a bus name at all. */
                if !app.state::<AppState>().demo {
                    let handle = app.handle().clone();
                    std::thread::spawn(move || {
                        if let Some(h) = mpris::start(&handle) {
                            let _ = handle.state::<AppState>().mpris.set(h);
                        }
                    });
                }
            }
            let state = app.state::<AppState>();
            restore_session(&state);
            emit_queue(app.handle(), &state);
            spawn_poller(app.handle());
            // Keep library browsers live when files are added/removed under
            // the music folder. Demo mode skips the watch: no real library.
            if !state.demo {
                library_watch::sync(app.handle());
            }
            // First-run zero-config: no music dir configured, ~/Music exists
            // and the queue is empty → seed it from ~/Music in the background
            // so music is on screen before Settings is ever opened.
            {
                let need_seed = state
                    .settings
                    .lock()
                    .map(|s| s.music_dir.is_none())
                    .unwrap_or(false)
                    && default_music_dir().is_some()
                    && state
                        .player
                        .lock()
                        .map(|p| p.queue().is_empty())
                        .unwrap_or(false);
                if need_seed {
                    let app = app.handle().clone();
                    std::thread::spawn(move || {
                        let state = app.state::<AppState>();
                        if let Ok(dir) = resolve_music_dir(&state, None) {
                            let items = scan_library_cached(&state, &dir);
                            if !items.is_empty() {
                                if let Ok(mut p) = state.player.lock() {
                                    if p.queue().is_empty() {
                                        // No pre-selected track: the queue
                                        // shows clean until the user plays;
                                        // Play still starts track 0 through
                                        // the stopped-queue transport rule.
                                        p.set_queue(items);
                                    }
                                }
                                emit_queue(&app, &state);
                            }
                        }
                    });
                }
            }
            if let Some(rodio) = &state.rodio {
                if let Ok(s) = state.settings.lock() {
                    rodio.eq().set(&s.eq_bands);
                    rodio.fx().set(&s.sound_fx);
                }
            }
            // Register before the first lifecycle sync: the startup close
            // then exercises the same handler path as runtime transitions.
            if let Some(player) = app.get_webview_window("player") {
                register_player_close_handler(app.handle(), &player);
            }
            let s = state.settings.lock().map_err(|e| e.to_string())?.clone();
            sync_hud_window(app.handle(), &s);
            sync_desk_lyrics_window(app.handle(), &s);
            sync_vibrancy(app.handle(), s.transparent_bg);
            build_tray(app.handle())?;
            register_media_hotkeys(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Noctbeat")
        .run(|app, event| {
            // Any exit path (last window closed, tray quit) persists the
            // in-flight play before the process dies.
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                if let Ok(mut t) = state.listen.lock() {
                    t.flush(&state.history, &state.history_path);
                };
                // Final position/settings flush — debounced periodic saves can
                // lag behind an abrupt quit even after their debounce expired.
                flush_position(
                    app,
                    &state.hud_pos_pending,
                    |s| s.hud_position,
                    |s, p| s.hud_position = Some(p),
                    true,
                );
                flush_position(
                    app,
                    &state.desk_lyrics_pos_pending,
                    |s| s.desk_lyrics_position,
                    |s, p| s.desk_lyrics_position = Some(p),
                    true,
                );
                write_deferred_settings(&state, true);
                write_session(&state);
            }
        });
}

/// Tray menu events run on the main thread; bounce next/prev to a worker
/// thread — same reason `media_control` is an async command.
fn tray_media_control(app: &tauri::AppHandle, cmd: Control) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let _ = media_control_inner(&state, cmd);
    });
}

/// Register OS-level media keys so play/pause/next/prev work even when
/// no Noctbeat window is focused. Skipped on Linux: the MPRIS2 server
/// already delivers desktop media keys there, and grabbing the keys
/// could double-fire controls.
#[cfg(not(target_os = "linux"))]
fn register_media_hotkeys(app: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut};
    let mut registered = 0usize;
    for code in [
        Code::MediaPlayPause,
        Code::MediaTrackNext,
        Code::MediaTrackPrevious,
        // Some keyboards emit Fast/Rewind for track skips instead of
        // Next/Previous — bind both so those keys work too.
        Code::MediaFastForward,
        Code::MediaRewind,
    ] {
        // Another app may already hold a key (Spotify, a browser):
        // skip that binding instead of failing startup.
        if app
            .global_shortcut()
            .register(Shortcut::new(None, code))
            .is_ok()
        {
            registered += 1;
        }
    }
    // On macOS every registration fails without Accessibility access —
    // say so once instead of leaving dead shortcuts unexplained.
    #[cfg(target_os = "macos")]
    if registered == 0 {
        eprintln!(
            "media keys unavailable: grant Noctbeat Accessibility access in \
             System Settings → Privacy & Security → Accessibility"
        );
    }
}

/// Linux uses the MPRIS2 server (started in `setup`) for media keys.
#[cfg(target_os = "linux")]
fn register_media_hotkeys(_app: &tauri::AppHandle) {}

fn build_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::TrayIconBuilder;
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let playpause = MenuItem::with_id(app, "playpause", "Play / Pause", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "Next track", true, None::<&str>)?;
    let prev = MenuItem::with_id(app, "prev", "Previous track", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let hud = MenuItem::with_id(app, "hud", "Floating HUD", true, None::<&str>)?;
    let dlyrics = MenuItem::with_id(app, "dlyrics", "Desktop lyrics", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open, &playpause, &next, &prev, &sep, &settings, &hud, &dlyrics, &quit,
        ],
    )?;
    // Owned 'static icon: the live tray state keeps a copy to restore when
    // the live cover is disabled, and `default_window_icon` is borrowed.
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))?;
    let default_icon = icon.clone();
    let tray = TrayIconBuilder::new()
        .icon(icon)
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => {
                // show_player clears hud_enabled first — otherwise the next
                // settings save re-hides the player under the HUD.
                let _ = show_player(app.clone());
            }
            "playpause" => tray_media_control(app, Control::PlayPause),
            "next" => tray_media_control(app, Control::Next),
            "prev" => tray_media_control(app, Control::Previous),
            "settings" => {
                let _ = show_player(app.clone());
                if let Some(w) = app.get_webview_window("player") {
                    let _ = w.eval("location.hash = '#/settings'");
                }
            }
            "hud" => {
                let state = app.state::<AppState>();
                if let Ok(mut s) = state.settings.lock() {
                    s.hud_enabled = !s.hud_enabled;
                    let s = s.clone();
                    let _ = s.save(&state.settings_path);
                    sync_hud_window(app, &s);
                    let _ = app.emit("settings", s);
                };
            }
            "dlyrics" => {
                let state = app.state::<AppState>();
                if let Ok(mut s) = state.settings.lock() {
                    s.desk_lyrics_enabled = !s.desk_lyrics_enabled;
                    let s = s.clone();
                    let _ = s.save(&state.settings_path);
                    sync_desk_lyrics_window(app, &s);
                    let _ = app.emit("settings", s);
                };
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    let state = app.state::<AppState>();
    if let Ok(mut t) = state.tray.lock() {
        *t = Some(tray);
    }
    if let Ok(mut d) = state.tray_default.lock() {
        *d = Some(default_icon);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poller_wake_preserves_wakeups_that_happen_before_waiting() {
        let wake = PollerWake::default();
        wake.wake();
        let started = std::time::Instant::now();
        let generation = wake.wait_since(0, std::time::Duration::from_secs(5));
        assert_eq!(generation, 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn poller_wait_stays_fast_for_playback_and_visible_energy() {
        let settled = EnergyUpdate {
            level: 0.0,
            beat: false,
            bpm: None,
            bands: [0.0; noctbeat_core::energy::BANDS],
        };
        let mut np = sample_now_playing(42_000, 100);
        np.status = PlaybackStatus::Playing;
        assert_eq!(poller_wait_ms(&np, &settled, false), POLL_ACTIVE_MS);

        np.status = PlaybackStatus::Paused;
        assert_eq!(poller_wait_ms(&np, &settled, false), POLL_IDLE_MS);
        assert_eq!(poller_wait_ms(&np, &settled, true), POLL_ACTIVE_MS);

        let mut visible = settled;
        visible.level = 0.2;
        assert_eq!(poller_wait_ms(&np, &visible, false), POLL_ACTIVE_MS);
    }

    #[test]
    fn timezone_transition_tables_are_sorted_before_aggregation() {
        let changes = sorted_tz_offsets(vec![
            TzOffsetChange {
                at_ms: 20,
                offset_minutes: 60,
            },
            TzOffsetChange {
                at_ms: 10,
                offset_minutes: -60,
            },
        ]);
        assert_eq!(changes[0].at_ms, 10);
        assert_eq!(changes[1].at_ms, 20);
    }

    #[test]
    fn continuous_settings_patch_excludes_mixed_batches() {
        assert!(continuous_settings_patch(&serde_json::json!({
            "glassOpacity": 70
        })));
        assert!(continuous_settings_patch(&serde_json::json!({
            "glassOpacity": 70,
            "crossfadeMs": 1000
        })));
        assert!(!continuous_settings_patch(&serde_json::json!({
            "glassOpacity": 70,
            "ambientBg": false
        })));
        assert!(!continuous_settings_patch(&serde_json::json!({})));
        assert!(!continuous_settings_patch(&serde_json::json!(null)));
    }

    #[test]
    fn listen_names_are_trimmed_capped_and_optional() {
        assert_eq!(
            clean_listen_name("  Fausto P  ".into()).as_deref(),
            Some("Fausto P")
        );
        assert_eq!(clean_listen_name("   ".into()), None);
        assert_eq!(
            clean_listen_name("a very long display name past the cap".into())
                .unwrap()
                .chars()
                .count(),
            32
        );
        let emoji = clean_listen_name("🎧".repeat(20)).unwrap();
        assert_eq!(emoji.chars().count(), 16);
        assert_eq!(emoji.encode_utf16().count(), 32);
    }

    #[test]
    fn catalog_video_matching_prefers_exact_titles() {
        assert_eq!(catalog_video_score("Get Lucky", "Get Lucky"), 3);
        assert!(catalog_video_score("Get Lucky (Radio Edit)", "Get Lucky") >= 2);
        assert_eq!(catalog_video_score("One More Time", "Get Lucky"), 0);
    }

    #[test]
    fn artwork_byte_cache_evicts_lru_to_stay_bounded() {
        let mut cache = ArtworkBytesCache::new();
        let chunk = std::sync::Arc::new(vec![1u8; 3 * 1024 * 1024]);
        cache.insert("a".into(), chunk.clone());
        cache.insert("b".into(), chunk.clone());
        assert!(cache.get("a").is_some());
        cache.insert("c".into(), chunk);

        assert!(cache.entries.contains_key("a"));
        assert!(!cache.entries.contains_key("b"));
        assert!(cache.entries.contains_key("c"));
        assert!(cache.total_bytes <= ARTWORK_CACHE_MAX_BYTES);
    }

    #[test]
    fn artwork_byte_cache_replacement_does_not_double_count() {
        let mut cache = ArtworkBytesCache::new();
        cache.insert("a".into(), std::sync::Arc::new(vec![1u8; 100]));
        cache.insert("a".into(), std::sync::Arc::new(vec![1u8; 200]));
        assert_eq!(cache.total_bytes, 200);
    }

    #[test]
    fn oversized_artwork_is_shared_in_flight_but_not_retained() {
        let mut cache = ArtworkBytesCache::new();
        cache.insert(
            "huge".into(),
            std::sync::Arc::new(vec![1u8; ARTWORK_CACHE_MAX_BYTES + 1]),
        );
        assert!(cache.entries.is_empty());
        assert_eq!(cache.total_bytes, 0);
    }

    #[test]
    fn mutable_file_artwork_bypasses_the_byte_cache() {
        let dir = std::env::temp_dir().join(format!("noctbeat-art-file-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cover.bin");
        std::fs::write(&path, b"one").unwrap();
        let url = format!("file://{}", path.display());
        assert_eq!(fetch_artwork(&url).unwrap().as_slice(), b"one");
        std::fs::write(&path, b"two").unwrap();
        assert_eq!(fetch_artwork(&url).unwrap().as_slice(), b"two");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn youtube_embed_uses_privacy_enhanced_supported_parameters() {
        let url = youtube_embed_url("abc123");
        assert!(url.starts_with("https://www.youtube-nocookie.com/embed/abc123?"));
        assert!(url.contains("enablejsapi=1"));
        assert!(url.contains("controls=0"));
        assert!(!url.contains("modestbranding"));
        assert!(!url.contains("mute=1"));
    }

    #[test]
    fn portable_settings_strip_secret_machine_and_transient_state() {
        let s = Settings {
            license_key: Some("secret".into()),
            audio_output: Some("Studio DAC".into()),
            hud_position: Some((10, 20)),
            desk_lyrics_position: Some((30, 40)),
            sleep_timer_ends_ms: Some(123),
            ..Default::default()
        };
        let value = portable_settings_value(&s).unwrap();
        assert!(value.get("licenseKey").is_none());
        assert!(value.get("audioOutput").is_none());
        assert!(value.get("hudPosition").is_none());
        assert!(value.get("deskLyricsPosition").is_none());
        assert!(value.get("sleepTimerEndsMs").is_none());
        assert!(value.get("theme").is_some());
    }

    #[test]
    fn settings_export_detects_live_settings_path() {
        assert!(same_path(
            Path::new("/tmp/noctbeat/settings.json"),
            Path::new("/tmp/noctbeat/settings.json")
        ));
        assert!(!same_path(
            Path::new("/tmp/noctbeat/backup.json"),
            Path::new("/tmp/noctbeat/settings.json")
        ));
    }

    #[test]
    fn settings_backup_envelope_roundtrips_and_strips_machine_state() {
        let s = Settings {
            license_key: Some("secret".into()),
            audio_output: Some("Studio DAC".into()),
            hud_position: Some((10, 20)),
            desk_lyrics_position: Some((30, 40)),
            sleep_timer_ends_ms: Some(123),
            language: "es".into(),
            listen_name: Some("Fausto P".into()),
            ..Default::default()
        };
        let value = settings_backup_value("0.1.0", &s).unwrap();
        assert_eq!(value["kind"], SETTINGS_BACKUP_KIND);
        assert_eq!(value["backupVersion"], SETTINGS_BACKUP_VERSION);
        assert!(value["settings"].get("licenseKey").is_none());
        assert!(value["settings"].get("audioOutput").is_none());
        assert!(value["settings"].get("hudPosition").is_none());
        let parsed = parse_settings_backup(&serde_json::to_string(&value).unwrap()).unwrap();
        assert_eq!(parsed.language, "es");
        assert_eq!(parsed.license_key, None);
        assert_eq!(parsed.listen_name.as_deref(), Some("Fausto P"));
    }

    #[test]
    fn legacy_bare_settings_backup_still_imports() {
        let s = Settings {
            language: "pt".into(),
            ..Default::default()
        };
        let parsed = parse_settings_backup(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(parsed.language, "pt");
    }

    #[test]
    fn newer_settings_backup_envelope_is_rejected() {
        let mut value = settings_backup_value("0.1.0", &Settings::default()).unwrap();
        value["backupVersion"] = serde_json::json!(SETTINGS_BACKUP_VERSION + 1);
        assert!(parse_settings_backup(&serde_json::to_string(&value).unwrap()).is_err());
    }

    #[test]
    fn importing_backup_preserves_machine_and_license_state() {
        let current = Settings {
            license_key: Some("current-license".into()),
            audio_output: Some("Studio DAC".into()),
            hud_position: Some((10, 20)),
            desk_lyrics_position: Some((30, 40)),
            sleep_timer_ends_ms: Some(123),
            sleep_end_of_track: true,
            ..Default::default()
        };
        let mut incoming = Settings::default();
        preserve_machine_settings(&mut incoming, &current);
        assert_eq!(incoming.license_key.as_deref(), Some("current-license"));
        assert_eq!(incoming.audio_output.as_deref(), Some("Studio DAC"));
        assert_eq!(incoming.hud_position, Some((10, 20)));
        assert_eq!(incoming.desk_lyrics_position, Some((30, 40)));
        assert_eq!(incoming.sleep_timer_ends_ms, Some(123));
        assert!(incoming.sleep_end_of_track);
    }

    #[test]
    fn normal_settings_update_preserves_command_owned_state() {
        let current = Settings {
            license_key: Some("current-license".into()),
            audio_output: Some("Studio DAC".into()),
            hud_always_on_top: false,
            hud_position: Some((10, 20)),
            desk_lyrics_position: Some((30, 40)),
            sleep_timer_ends_ms: Some(123),
            eq_preset: "custom".into(),
            eq_bands: vec![1.0, -2.0, 3.0, -4.0, 5.0],
            sound_fx: "reverb".into(),
            ..Default::default()
        };
        let mut incoming = Settings {
            license_key: None,
            audio_output: None,
            hud_always_on_top: true,
            hud_position: None,
            desk_lyrics_position: None,
            sleep_timer_ends_ms: None,
            eq_preset: "flat".into(),
            eq_bands: vec![0.0; 5],
            sound_fx: "off".into(),
            language: "es".into(),
            ..Default::default()
        };
        preserve_command_owned_settings(&mut incoming, &current);
        assert_eq!(incoming.license_key.as_deref(), Some("current-license"));
        assert_eq!(incoming.audio_output.as_deref(), Some("Studio DAC"));
        assert!(!incoming.hud_always_on_top);
        assert_eq!(incoming.hud_position, Some((10, 20)));
        assert_eq!(incoming.desk_lyrics_position, Some((30, 40)));
        assert_eq!(incoming.sleep_timer_ends_ms, Some(123));
        assert_eq!(incoming.eq_preset, "custom");
        assert_eq!(incoming.eq_bands, vec![1.0, -2.0, 3.0, -4.0, 5.0]);
        assert_eq!(incoming.sound_fx, "reverb");
        assert_eq!(incoming.language, "es");
    }

    #[test]
    fn settings_patch_merges_only_requested_preferences() {
        let current = Settings {
            language: "en".into(),
            crossfade_ms: 3_000,
            eq_preset: "custom".into(),
            eq_bands: vec![1.0, -2.0, 3.0, -4.0, 5.0],
            sound_fx: "reverb".into(),
            audio_output: Some("Studio DAC".into()),
            ..Default::default()
        };
        let merged = merge_settings_patch(
            &current,
            &serde_json::json!({"language": "es", "crossfadeMs": 8_000, "privateSession": true}),
        )
        .unwrap();
        assert_eq!(merged.language, "es");
        assert_eq!(merged.crossfade_ms, 8_000);
        assert!(merged.private_session);
        assert_eq!(merged.eq_preset, "custom");
        assert_eq!(merged.eq_bands, vec![1.0, -2.0, 3.0, -4.0, 5.0]);
        assert_eq!(merged.sound_fx, "reverb");
        assert_eq!(merged.audio_output.as_deref(), Some("Studio DAC"));
    }

    #[test]
    fn settings_patch_rejects_unknown_malformed_and_command_owned_keys() {
        let current = Settings::default();
        assert!(merge_settings_patch(&current, &serde_json::json!({"notASetting": true})).is_err());
        assert!(merge_settings_patch(&current, &serde_json::json!({"language": 3})).is_err());
        assert!(merge_settings_patch(&current, &serde_json::json!({"audioOutput": null})).is_err());
        assert!(merge_settings_patch(&current, &serde_json::json!(null)).is_err());
    }

    fn session_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "noctbeat-session-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_session(position_ms: u64) -> SessionState {
        SessionState {
            items: vec![QueueItem {
                track: Track {
                    id: "artist — title".into(),
                    title: "title".into(),
                    artist: "artist".into(),
                    album: "album".into(),
                    artwork_url: String::new(),
                    duration_ms: 180_000,
                },
                path: "/music/song.mp3".into(),
            }],
            index: Some(0),
            position_ms,
            repeat: RepeatMode::All,
            shuffle: false,
        }
    }

    fn sample_now_playing(position_ms: u64, updated_at_ms: u64) -> NowPlaying {
        NowPlaying {
            track: Some(Track {
                id: "artist — title".into(),
                title: "title".into(),
                artist: "artist".into(),
                album: "album".into(),
                artwork_url: String::new(),
                duration_ms: 180_000,
            }),
            status: PlaybackStatus::Paused,
            position_ms,
            playback_rate: 1.0,
            progressing: true,
            source_position_ms: None,
            source: "local".into(),
            updated_at_ms,
        }
    }

    fn tracker_now_playing(
        position_ms: u64,
        status: PlaybackStatus,
        source_position_ms: Option<u64>,
    ) -> NowPlaying {
        NowPlaying {
            track: Some(Track {
                id: "artist — title".into(),
                title: "title".into(),
                artist: "artist".into(),
                album: "album".into(),
                artwork_url: String::new(),
                duration_ms: 180_000,
            }),
            status,
            position_ms,
            playback_rate: 1.0,
            progressing: true,
            source_position_ms,
            source: "browser".into(),
            updated_at_ms: 1_000,
        }
    }

    fn feed_browser_cycles(
        tracker: &mut ListenTracker,
        hist: &Mutex<History>,
        path: &std::path::Path,
        cycles: u64,
    ) -> u64 {
        let mut last_report_pos = 1_000;
        for cycle in 0..cycles {
            let report_pos = 1_000 + cycle * 1_500;
            last_report_pos = report_pos;
            let exact = tracker_now_playing(report_pos, PlaybackStatus::Playing, None);
            assert!(!tracker.update(&exact, 200, hist, path));
            for step in 1..8 {
                let estimated = tracker_now_playing(
                    report_pos + step * 200,
                    PlaybackStatus::Playing,
                    Some(report_pos),
                );
                assert!(!tracker.update(&estimated, 200, hist, path));
            }
        }
        last_report_pos
    }

    #[test]
    fn listen_tracker_ignores_correction_from_estimated_browser_positions() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-estimated-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let last_report_pos = feed_browser_cycles(&mut tracker, &hist, &path, 19);
        let paused_exact = tracker_now_playing(last_report_pos + 100, PlaybackStatus::Paused, None);
        assert!(!tracker.update(&paused_exact, 200, &hist, &path));
        assert!(hist.lock().unwrap().records.is_empty());
        let stopped = tracker_now_playing(last_report_pos + 100, PlaybackStatus::Stopped, None);
        assert!(tracker.update(&stopped, 200, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn listen_tracker_ignores_buffering_correction_from_estimates() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-buffering-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let frozen_pos = feed_browser_cycles(&mut tracker, &hist, &path, 19);
        let buffering_exact = tracker_now_playing(frozen_pos, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&buffering_exact, 200, &hist, &path));
        assert!(hist.lock().unwrap().records.is_empty());
    }

    #[test]
    fn listen_tracker_still_splits_browser_repeats_after_estimates() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-repeat-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        feed_browser_cycles(&mut tracker, &hist, &path, 19);
        let repeat = tracker_now_playing(1_000, PlaybackStatus::Playing, None);
        assert!(tracker.update(&repeat, 200, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn private_session_suppresses_discord_presence() {
        let mut settings = Settings {
            discord_rpc: true,
            ..Default::default()
        };
        assert!(discord_rpc_enabled(&settings));
        settings.private_session = true;
        assert!(!discord_rpc_enabled(&settings));
    }

    #[test]
    fn private_session_drops_inflight_listens_and_never_records() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-private-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        for i in 0..150 {
            let np = tracker_now_playing(1_000 + i * 100, PlaybackStatus::Playing, None);
            assert!(!tracker.update(&np, 200, &hist, &path));
        }
        assert!(tracker.ms >= play_threshold_ms(180_000));

        tracker.set_private(true);
        assert!(tracker.track.is_none());
        assert_eq!(tracker.ms, 0);
        assert!(!tracker.flush(&hist, &path));
        assert!(hist.lock().unwrap().records.is_empty());

        for i in 0..150 {
            let np = tracker_now_playing(1_000 + i * 100, PlaybackStatus::Playing, None);
            assert!(!tracker.update(&np, 200, &hist, &path));
        }
        let stopped = tracker_now_playing(16_000, PlaybackStatus::Stopped, None);
        assert!(!tracker.update(&stopped, 200, &hist, &path));
        assert!(hist.lock().unwrap().records.is_empty());
    }

    #[test]
    fn leaving_private_session_does_not_recredit_private_head_start() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-private-head-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let mut np = tracker_now_playing(0, PlaybackStatus::Playing, None);
        if let Some(track) = np.track.as_mut() {
            track.duration_ms = 2_000;
        }

        tracker.set_private(true);
        for position in [0, 400, 800, 1_200, 1_600] {
            np.position_ms = position;
            assert!(!tracker.update(&np, 200, &hist, &path));
        }
        tracker.set_private(false);

        np.position_ms = 1_600;
        assert!(!tracker.update(&np, 200, &hist, &path));
        assert_eq!(tracker.ms, 0);
        np.position_ms = 1_800;
        assert!(!tracker.update(&np, 200, &hist, &path));
        assert_eq!(tracker.ms, 200);
        np.status = PlaybackStatus::Stopped;
        assert!(!tracker.update(&np, 200, &hist, &path));
        assert!(hist.lock().unwrap().records.is_empty());
    }

    #[test]
    fn replay_after_private_track_end_counts_public_head_start() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-private-replay-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let mut np = tracker_now_playing(0, PlaybackStatus::Playing, None);
        if let Some(track) = np.track.as_mut() {
            track.duration_ms = 2_000;
        }

        tracker.set_private(true);
        assert!(!tracker.update(&np, 200, &hist, &path));
        np.status = PlaybackStatus::Stopped;
        assert!(!tracker.update(&np, 200, &hist, &path));
        tracker.set_private(false);

        np.status = PlaybackStatus::Playing;
        np.position_ms = 1_600;
        assert!(!tracker.update(&np, 200, &hist, &path));
        np.position_ms = 1_800;
        assert!(!tracker.update(&np, 200, &hist, &path));
        np.status = PlaybackStatus::Stopped;
        assert!(tracker.update(&np, 200, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn leaving_private_session_resumes_history_accounting() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-unprivate-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        tracker.set_private(true);
        tracker.set_private(false);

        for i in 0..150 {
            let np = tracker_now_playing(1_000 + i * 100, PlaybackStatus::Playing, None);
            assert!(!tracker.update(&np, 200, &hist, &path));
        }
        let stopped = tracker_now_playing(16_000, PlaybackStatus::Stopped, None);
        assert!(tracker.update(&stopped, 200, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn listen_tracker_excludes_idle_time_before_a_resume() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-resume-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();

        let started = tracker_now_playing(0, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&started, 1_000, &hist, &path));
        assert_eq!(tracker.ms, 0);
        let playing = tracker_now_playing(200, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&playing, 200, &hist, &path));
        assert_eq!(tracker.ms, 200);

        let paused = tracker_now_playing(200, PlaybackStatus::Paused, None);
        assert!(!tracker.update(&paused, 200, &hist, &path));
        assert_eq!(tracker.ms, 400);
        let resumed = tracker_now_playing(200, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&resumed, 1_000, &hist, &path));
        assert_eq!(tracker.ms, 400);
        let progressed = tracker_now_playing(400, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&progressed, 200, &hist, &path));
        assert_eq!(tracker.ms, 600);
    }

    #[test]
    fn listen_tracker_counts_the_final_interval_of_a_completed_short_track() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-short-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let mut started = tracker_now_playing(0, PlaybackStatus::Playing, None);
        if let Some(track) = started.track.as_mut() {
            track.duration_ms = 1_000;
        }
        assert!(!tracker.update(&started, 500, &hist, &path));
        let middle = tracker_now_playing(500, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&middle, 500, &hist, &path));
        let stopped = tracker_now_playing(1_000, PlaybackStatus::Stopped, None);
        assert!(tracker.update(&stopped, 500, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn listen_tracker_does_not_credit_a_backward_seek_destination() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-scrub-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        let started = tracker_now_playing(5_000, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&started, 200, &hist, &path));
        let playing = tracker_now_playing(5_200, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&playing, 200, &hist, &path));
        let scrubbed = tracker_now_playing(1_000, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&scrubbed, 200, &hist, &path));
        assert_eq!(tracker.ms, 0);
        let replayed = tracker_now_playing(1_200, PlaybackStatus::Playing, None);
        assert!(!tracker.update(&replayed, 200, &hist, &path));
        assert_eq!(tracker.ms, 200);
    }

    #[test]
    fn listen_tracker_still_splits_exact_rewinds() {
        let dir = std::env::temp_dir().join(format!("noctbeat-listen-exact-{}", now_ms()));
        let hist = Mutex::new(History::default());
        let path = dir.join("history.json");
        let mut tracker = ListenTracker::default();
        for i in 0..150 {
            let np = tracker_now_playing(1_000 + i * 100, PlaybackStatus::Playing, None);
            assert!(!tracker.update(&np, 200, &hist, &path));
        }
        let rewound = tracker_now_playing(1_000, PlaybackStatus::Playing, None);
        assert!(tracker.update(&rewound, 200, &hist, &path));
        assert_eq!(hist.lock().unwrap().records.len(), 1);
    }

    #[test]
    fn now_playing_emit_key_ignores_only_the_snapshot_timestamp() {
        let mut np = sample_now_playing(42_000, 100);
        let first = now_playing_emit_key(&np);
        np.updated_at_ms = 200;
        assert_eq!(first, now_playing_emit_key(&np));
        np.position_ms += 200;
        assert_ne!(first, now_playing_emit_key(&np));
    }

    #[test]
    fn now_playing_emit_key_includes_metadata_changes() {
        let mut np = sample_now_playing(42_000, 100);
        let first = now_playing_emit_key(&np);
        np.track.as_mut().unwrap().artwork_url = "file:///art.jpg".into();
        assert_ne!(first, now_playing_emit_key(&np));
    }

    #[test]
    fn energy_settled_only_accepts_invisible_silence_tails() {
        let mut energy = EnergyUpdate {
            level: 0.001,
            beat: false,
            bpm: None,
            bands: [0.001; noctbeat_core::energy::BANDS],
        };
        assert!(energy_settled(&energy));
        energy.level = 0.0011;
        assert!(!energy_settled(&energy));
        energy.level = 0.001;
        energy.bands[7] = 0.0011;
        assert!(!energy_settled(&energy));
        energy.bands[7] = 0.001;
        energy.beat = true;
        assert!(!energy_settled(&energy));
    }

    #[test]
    fn energy_equivalence_filters_invisible_noise_but_not_real_changes() {
        let base = EnergyUpdate {
            level: 0.5,
            beat: false,
            bpm: Some(120.0),
            bands: [0.25; noctbeat_core::energy::BANDS],
        };
        let mut noise = base;
        noise.level += 0.001;
        noise.bands[3] += 0.001;
        noise.bpm = noise.bpm.map(|bpm| bpm + 0.001);
        assert!(energy_equivalent(&base, &noise));

        let mut visible = base;
        visible.level += 0.01;
        assert!(!energy_equivalent(&base, &visible));
        let mut beat = base;
        beat.beat = true;
        assert!(!energy_equivalent(&base, &beat));
    }

    #[test]
    fn atomic_write_text_replaces_files_without_temp_leftovers() {
        let dir = session_test_dir("atomic");
        let path = dir.join("nested/session.json");
        atomic_write_text(&path, "first").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        atomic_write_text(&path, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        let leftovers = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_writer_skips_unchanged_snapshots_and_recreates_replaced_files() {
        let dir = session_test_dir("unchanged");
        let path = dir.join("session.json");
        let mut writer = SessionWriter::default();
        let session = sample_session(42_000);

        assert_eq!(
            writer.write(&path, Some(session.clone())),
            SessionWriteOutcome::Written
        );
        assert_eq!(
            writer.write(&path, Some(session.clone())),
            SessionWriteOutcome::Unchanged
        );
        std::fs::write(&path, "external replacement").unwrap();
        assert_eq!(
            writer.write(&path, Some(session.clone())),
            SessionWriteOutcome::Written
        );
        assert_eq!(
            writer.write(&path, Some(session.clone())),
            SessionWriteOutcome::Unchanged
        );
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            writer.write(&path, Some(session.clone())),
            SessionWriteOutcome::Written
        );
        assert!(path.is_file());
        assert_eq!(
            writer.write(&path, Some(sample_session(43_000))),
            SessionWriteOutcome::Written
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_writer_removes_empty_sessions_once() {
        let dir = session_test_dir("empty");
        let path = dir.join("session.json");
        let mut writer = SessionWriter::default();

        assert_eq!(writer.write(&path, None), SessionWriteOutcome::Removed);
        assert_eq!(writer.write(&path, None), SessionWriteOutcome::Unchanged);
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(writer.write(&path, None), SessionWriteOutcome::Removed);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_file_artwork_urls_bypass_palette_cache() {
        assert!(!cacheable_palette_url("file:///tmp/noctbeat-cover.png"));
        assert!(cacheable_palette_url(
            "/home/me/.local/share/noctbeat/art/ab12-100.img"
        ));
        assert!(cacheable_palette_url("https://images.example/cover.jpg"));
    }

    #[test]
    fn cancelled_palette_leader_removes_its_job_key() {
        let jobs: Mutex<std::collections::HashMap<String, std::sync::Arc<PaletteJob>>> =
            Mutex::new(std::collections::HashMap::new());
        let key = "https://images.example/cover.jpg".to_string();
        jobs.lock().unwrap().insert(
            key.clone(),
            std::sync::Arc::new(PaletteJob {
                result: tokio::sync::watch::channel(None).1,
            }),
        );
        {
            let _cleanup = JobCleanup {
                jobs: &jobs,
                key: key.clone(),
            };
        }
        assert!(jobs.lock().unwrap().is_empty());
    }

    #[test]
    fn firefox_manifest_uses_gecko_background_and_identity() {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../extension/manifest.json"
        ))
        .unwrap();
        let out = firefox_manifest_text(&src).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(manifest["background"]["scripts"][0], "background.js");
        assert!(manifest["background"].get("service_worker").is_none());
        assert_eq!(
            manifest["browser_specific_settings"]["gecko"]["id"],
            "bridge@noctbeat.app"
        );
        assert_eq!(
            manifest["browser_specific_settings"]["gecko"]["data_collection_permissions"]
                ["required"][0],
            "websiteActivity"
        );
    }

    #[test]
    fn eot_preempt_due_only_inside_final_window() {
        let mk = |position_ms: u64, duration_ms: u64, status: PlaybackStatus| NowPlaying {
            track: Some(Track {
                id: "t".into(),
                title: "t".into(),
                artist: "a".into(),
                album: String::new(),
                artwork_url: String::new(),
                duration_ms,
            }),
            status,
            position_ms,
            playback_rate: 1.0,
            progressing: true,
            source_position_ms: None,
            source: "youtube".into(),
            updated_at_ms: 0,
        };
        assert!(eot_preempt_due(&mk(
            59_500,
            60_000,
            PlaybackStatus::Playing
        )));
        assert!(!eot_preempt_due(&mk(
            59_000,
            60_000,
            PlaybackStatus::Playing
        )));
        // Paused or positionless tracks never trigger, even inside the window.
        assert!(!eot_preempt_due(&mk(
            59_500,
            60_000,
            PlaybackStatus::Paused
        )));
        assert!(!eot_preempt_due(&mk(0, 60_000, PlaybackStatus::Playing)));
        // Streams/unknown durations never trigger.
        assert!(!eot_preempt_due(&mk(500, 0, PlaybackStatus::Playing)));
    }
}
