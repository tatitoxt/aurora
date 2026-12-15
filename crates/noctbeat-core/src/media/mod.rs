//! Now-playing detection. One trait, several platform sources, a mock for
//! tests and demo mode, and a null fallback when nothing is available.
//!
//! Platform implementations live in sibling modules:
//! - `mpris`      — Linux, MPRIS over D-Bus (real)
//! - `osascript`  — macOS, AppleScript bridges for Music.app and Spotify (real)
//! - `smtc`       — Windows, GlobalSystemMediaTransportControls (real)
//! - `demo`       — scripted source used by E2E and demo mode

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("no supported now-playing source on this platform")]
    Unsupported,
    #[error("media source error: {0}")]
    Source(String),
    #[error("media control failed: {0}")]
    Control(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    /// Stable identity for change detection: "artist — title" is fine.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `mpris:artUrl` or equivalent; may be a file:// or http(s) URL. May be empty.
    pub artwork_url: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

fn default_playback_rate() -> f32 {
    1.0
}

fn default_progressing() -> bool {
    true
}

/// Clamp a source-reported speed to the range browser media supports and
/// fall back to normal speed for missing/invalid values.
pub fn sanitize_playback_rate(rate: f32) -> f32 {
    if rate.is_finite() && rate > 0.0 {
        rate.clamp(0.0625, 16.0)
    } else {
        1.0
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    pub track: Option<Track>,
    pub status: PlaybackStatus,
    pub position_ms: u64,
    /// Source-reported speed multiplier. Defaults to normal speed so
    /// snapshots from older app/extension versions stay compatible.
    #[serde(default = "default_playback_rate")]
    pub playback_rate: f32,
    /// Whether the source is actually advancing right now. False while a
    /// browser stream buffers or seeks; defaults true for older senders.
    #[serde(default = "default_progressing")]
    pub progressing: bool,
    /// Position contained in the source's latest report before client-side
    /// extrapolation. None when `position_ms` is itself the source report.
    #[serde(skip)]
    pub source_position_ms: Option<u64>,
    /// Which source produced this snapshot ("local", "mpris", "demo", ...).
    pub source: String,
    /// Unix milliseconds when this snapshot was taken.
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    PlayPause,
    Next,
    Previous,
}

/// A source of now-playing information plus transport control.
pub trait NowPlayingSource: Send {
    /// Human name for diagnostics, e.g. "mpris", "smtc", "demo".
    fn name(&self) -> &'static str;
    /// Snapshot of what is playing right now.
    fn poll(&mut self) -> Result<NowPlaying, MediaError>;
    /// Snapshot bypassing implementation-level caches for correctness-critical
    /// routing. Sources without a cache can use their normal poll.
    fn poll_uncached(&mut self) -> Result<NowPlaying, MediaError> {
        self.poll()
    }
    /// Transport control. Sources that cannot control return Err(Control(..)).
    fn control(&mut self, cmd: Control) -> Result<(), MediaError>;
    /// Browser-extension bridge state, when this source wraps the
    /// listener: (fresh reporting tabs, provider host of the active tab).
    /// None for sources with no extension layer.
    fn ext_status(&self) -> Option<(usize, Option<String>)> {
        None
    }
    /// Provider hosts of every fresh extension tab.
    fn ext_providers(&self) -> Vec<String> {
        Vec::new()
    }
    /// YouTube video id of an extension tab on a watch page whose track is
    /// `artist` / `title` (so local audio never gets an unrelated clip).
    fn ext_video_id(&self, _artist: &str, _title: &str) -> Option<String> {
        None
    }
    /// Ask a connected `provider` tab ("spotify", "youtube", ...) to search
    /// `query` and play the first match. False when no such tab reports.
    fn play_in_tab(&mut self, _provider: &str, _query: &str) -> bool {
        false
    }
    /// Epoch ms of the freshest natural media end reported through the
    /// extension layer ('ended' event latch). None for sources without a
    /// natural-end signal — pause/skip transitions are deliberately not
    /// treated as ends.
    fn natural_end_at_ms(&self) -> Option<u64> {
        None
    }
}

/// Source used when nothing real is available: reports Stopped.
pub struct NullSource;

impl NowPlayingSource for NullSource {
    fn name(&self) -> &'static str {
        "null"
    }
    fn poll(&mut self) -> Result<NowPlaying, MediaError> {
        Ok(NowPlaying {
            track: None,
            status: PlaybackStatus::Stopped,
            position_ms: 0,
            playback_rate: 1.0,
            progressing: false,
            source_position_ms: None,
            source: "null".into(),
            updated_at_ms: now_ms(),
        })
    }
    fn control(&mut self, _cmd: Control) -> Result<(), MediaError> {
        Err(MediaError::Control("null source".into()))
    }
}

/// Platform dispatch: the browser-extension source wrapping the OS source
/// (MPRIS on Linux, osascript on macOS, SMTC on Windows). Falls back to
/// `NullSource` where no OS implementation exists yet.
pub fn platform_source() -> Box<dyn NowPlayingSource> {
    Box::new(browser::BrowserSource::new(platform_inner()))
}

fn platform_inner() -> Box<dyn NowPlayingSource> {
    #[cfg(target_os = "linux")]
    {
        match crate::media::mpris::MprisSource::new() {
            Ok(s) => return Box::new(s),
            Err(_) => return Box::new(NullSource),
        }
    }
    #[cfg(target_os = "macos")]
    {
        return Box::new(crate::media::osascript::OsascriptSource::new());
    }
    #[cfg(target_os = "windows")]
    {
        match crate::media::smtc::SmtcSource::new() {
            Ok(s) => return Box::new(s),
            Err(_) => return Box::new(NullSource),
        }
    }
    #[allow(unreachable_code)]
    Box::new(NullSource)
}

/// Demo source for E2E and `--mock` runs: cycles a fixed playlist and
/// advances position at real wall-clock speed while "playing".
/// Implementation: `demo.rs`.
pub use demo::DemoSource;

pub mod browser;
pub mod demo;
// Platform modules (implemented in crates/noctbeat-core/src/media/):
// osascript is process-spawning rather than FFI, so compiling it everywhere
// keeps its parser under Linux CI coverage even though platform dispatch only
// instantiates it on macOS.
#[cfg(target_os = "linux")]
pub mod mpris;
pub mod osascript;
#[cfg(target_os = "windows")]
pub mod smtc;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
