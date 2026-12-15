//! Browser-extension now-playing source (the iBaila model): a tiny HTTP
//! listener on 127.0.0.1 receives state POSTed by the Noctbeat browser
//! extension (Chrome/Edge/Firefox) and hands queued transport commands back
//! in the same response, so one round trip carries state in and controls
//! out. When the extension has not reported recently, calls fall through to
//! the wrapped platform source.
//!
//! Several music tabs may report at once: each carries a `tabId`, and the
//! tab currently *playing* wins (most recent wins ties and idle tabs).
//! Queued commands are only handed to the active tab's response.

use std::collections::HashMap;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::net::{find, read_chunk, ConnectionGuard};

use super::{
    now_ms, sanitize_playback_rate, Control, MediaError, NowPlaying, NowPlayingSource,
    PlaybackStatus, Track,
};

pub const PORT: u16 = 17893;
/// A snapshot older than this counts as "tab went quiet".
const STALE: Duration = Duration::from_millis(4_000);
/// OS now-playing APIs are much more expensive than the in-memory extension
/// snapshot: osascript spawns a process and MPRIS/SMTC cross IPC boundaries.
/// Query them at most this often and interpolate between reports instead.
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(750);
const MAX_BODY: usize = 64 * 1024;
/// Bridge metadata headers are small. Cap incomplete header blocks separately
/// so a slow sender cannot grow the per-connection buffer before authorization.
const MAX_HEAD: usize = 8 * 1024;
/// The bridge serves one connection per blocking thread. Cap live connections
/// so a web page spraying loopback connections cannot exhaust memory or thread
/// creation before the CSRF checks even see a complete request.
const MAX_CONNECTIONS: usize = 32;
/// Read timeouts alone reset whenever a slow drip sends another byte. Bound
/// total header/body time so every accepted connection has a finite lifetime.
const HEADER_TIMEOUT: Duration = Duration::from_secs(2);
const BODY_TIMEOUT: Duration = Duration::from_secs(3);

struct TabState {
    np: NowPlaying,
    received_at: Instant,
    /// YouTube video id when the tab is a watch page (official embed backdrop).
    video_id: Option<String>,
}

#[derive(Default)]
struct Shared {
    tabs: HashMap<String, TabState>,
    commands: Vec<Control>,
    /// Pending "search and play" for a provider's tab: (provider, query, queued at).
    play: Option<(String, String, Instant)>,
    /// Freshest natural media end reported by any tab (epoch ms). Only the
    /// extension's 'ended' latch proves a track finished by itself; the
    /// end-of-track sleep timer compares it against its arm time.
    last_end_at_ms: u64,
}

/// A pending tab play expires if no matching tab picks it up in time.
const PLAY_TTL: Duration = Duration::from_secs(15);

/// Picker id for an extension-reported provider host.
pub fn provider_id(host: &str) -> &'static str {
    let h = host.to_ascii_lowercase();
    if h.contains("spotify") {
        "spotify"
    } else if h.contains("youtube") {
        "youtube"
    } else if h.contains("soundcloud") {
        "soundcloud"
    } else if h.contains("apple") {
        "apple"
    } else if h.contains("tidal") {
        "tidal"
    } else if h.contains("amazon") {
        "amazon"
    } else {
        "browser"
    }
}

fn extrapolated_tab_np(t: &TabState, now: Instant) -> NowPlaying {
    let mut np = t.np.clone();
    np.source_position_ms = Some(t.np.position_ms);
    if np.status == PlaybackStatus::Playing && np.progressing {
        let elapsed_ms = now.saturating_duration_since(t.received_at).as_millis() as f32;
        let advance_ms = (elapsed_ms * t.np.playback_rate).round() as u64;
        np.position_ms += advance_ms;
    }
    np
}

impl Shared {
    /// The freshest snapshot: a *playing* tab beats an idle one, most
    /// recent report wins. `now` is passed so tests can simulate staleness.
    fn active(&self) -> Option<(&String, &TabState)> {
        let fresh = |t: &&TabState| t.received_at.elapsed() < STALE;
        self.tabs
            .iter()
            .filter(|(_, t)| fresh(t))
            .max_by_key(|(_, t)| (t.np.status == PlaybackStatus::Playing, t.received_at))
    }
}

pub struct BrowserSource {
    shared: Arc<Mutex<Shared>>,
    fallback: Box<dyn NowPlayingSource>,
    fallback_cache: Option<(Instant, NowPlaying)>,
}

impl BrowserSource {
    /// Wrap another source; the extension wins while its reports are fresh.
    pub fn new(fallback: Box<dyn NowPlayingSource>) -> Self {
        Self::with_port(fallback, PORT)
    }

    pub fn with_port(fallback: Box<dyn NowPlayingSource>, port: u16) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        spawn_server(Arc::clone(&shared), port);
        Self {
            shared,
            fallback,
            fallback_cache: None,
        }
    }

    fn fresh(&self) -> bool {
        self.shared.lock().unwrap().active().is_some()
    }

    fn poll_fallback(&mut self) -> Result<NowPlaying, MediaError> {
        let now = Instant::now();
        if let Some((received_at, cached)) = &self.fallback_cache {
            if cached.status != PlaybackStatus::Playing
                && now.saturating_duration_since(*received_at) < FALLBACK_POLL_INTERVAL
            {
                let mut out = cached.clone();
                out.source_position_ms = cached.source_position_ms.or(Some(cached.position_ms));
                out.updated_at_ms = now_ms();
                return Ok(out);
            }
        }
        let np = self.fallback.poll()?;
        self.fallback_cache = Some((now, np.clone()));
        Ok(np)
    }
}

impl NowPlayingSource for BrowserSource {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn poll(&mut self) -> Result<NowPlaying, MediaError> {
        if !self.fresh() {
            return self.poll_fallback();
        }
        let s = self.shared.lock().unwrap();
        let now = Instant::now();
        let mut np = s
            .active()
            .map(|(_, t)| extrapolated_tab_np(t, now))
            .unwrap_or(NowPlaying {
                track: None,
                status: PlaybackStatus::Stopped,
                position_ms: 0,
                playback_rate: 1.0,
                progressing: false,
                source_position_ms: None,
                source: "browser".into(),
                updated_at_ms: 0,
            });
        if let Some(tr) = &np.track {
            if tr.duration_ms > 0 {
                np.position_ms = np.position_ms.min(tr.duration_ms);
            }
        }
        np.updated_at_ms = now_ms();
        Ok(np)
    }

    fn poll_uncached(&mut self) -> Result<NowPlaying, MediaError> {
        if self.fresh() {
            return self.poll();
        }
        let now = Instant::now();
        let np = self.fallback.poll()?;
        self.fallback_cache = Some((now, np.clone()));
        Ok(np)
    }

    fn control(&mut self, cmd: Control) -> Result<(), MediaError> {
        if self.fresh() {
            self.shared.lock().unwrap().commands.push(cmd);
            Ok(())
        } else {
            self.fallback.control(cmd)
        }
    }

    fn ext_status(&self) -> Option<(usize, Option<String>)> {
        let s = self.shared.lock().unwrap();
        let fresh = s
            .tabs
            .values()
            .filter(|t| t.received_at.elapsed() < STALE)
            .count();
        let provider = s.active().map(|(_, t)| t.np.source.clone());
        Some((fresh, provider))
    }

    fn ext_providers(&self) -> Vec<String> {
        let s = self.shared.lock().unwrap();
        let mut v: Vec<String> = s
            .tabs
            .values()
            .filter(|t| t.received_at.elapsed() < STALE)
            .map(|t| t.np.source.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn natural_end_at_ms(&self) -> Option<u64> {
        let end = self.shared.lock().unwrap().last_end_at_ms;
        (end > 0).then_some(end)
    }

    fn ext_video_id(&self, artist: &str, title: &str) -> Option<String> {
        let norm = |x: &str| x.trim().to_lowercase();
        let (artist, title) = (norm(artist), norm(title));
        let s = self.shared.lock().unwrap();
        s.tabs
            .values()
            .filter(|t| t.received_at.elapsed() < STALE)
            .filter(|t| {
                t.np.track
                    .as_ref()
                    .is_some_and(|k| norm(&k.title) == title && norm(&k.artist) == artist)
            })
            .max_by_key(|t| (t.np.status == PlaybackStatus::Playing, t.received_at))
            .and_then(|t| t.video_id.clone())
    }

    fn play_in_tab(&mut self, provider: &str, query: &str) -> bool {
        let mut s = self.shared.lock().unwrap();
        let has_tab = s
            .tabs
            .values()
            .any(|t| t.received_at.elapsed() < STALE && provider_id(&t.np.source) == provider);
        if has_tab {
            s.play = Some((provider.to_string(), query.to_string(), Instant::now()));
        }
        has_tab
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    tab_id: Option<String>,
    provider: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    artwork_url: Option<String>,
    duration_ms: Option<u64>,
    position_ms: Option<u64>,
    playback_rate: Option<f32>,
    playing: Option<bool>,
    progressing: Option<bool>,
    /// Epoch ms of the tab's last natural media end ('ended' event latch).
    ended_at: Option<u64>,
    url: Option<String>,
}

/// Returns the tab id this update belongs to. Falls back to provider+url so
/// older extensions still get distinct slots per site/page.
fn tab_key(u: &Update) -> String {
    u.tab_id
        .clone()
        .or_else(|| u.url.clone())
        .unwrap_or_else(|| u.provider.clone().unwrap_or_else(|| "browser".into()))
}

/// Video id of a YouTube / YouTube Music watch URL (`?v=` / `&v=`).
fn youtube_video_id(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    if !(host == "youtube.com" || host.ends_with(".youtube.com")) {
        return None;
    }
    let query = path.strip_prefix("watch?")?;
    let id = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("v="))?
        .split('#')
        .next()?;
    let ok = !id.is_empty()
        && id.len() <= 16
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| id.to_owned())
}

fn apply_update(s: &mut Shared, u: Update) {
    if let Some(ended_at) = u.ended_at {
        s.last_end_at_ms = s.last_end_at_ms.max(ended_at);
    }
    let key = tab_key(&u);
    let video_id = u.url.as_deref().and_then(youtube_video_id);
    let playback_rate = sanitize_playback_rate(u.playback_rate.unwrap_or(1.0));
    let provider = u.provider.clone().unwrap_or_else(|| "browser".into());
    let title = u.title.clone().unwrap_or_default();
    let artist = u.artist.clone().unwrap_or_default();
    let empty = title.is_empty();
    let np = NowPlaying {
        track: if empty {
            None
        } else {
            Some(Track {
                id: format!("{provider}:{artist}:{title}"),
                title,
                artist,
                album: u.album.unwrap_or_default(),
                artwork_url: u.artwork_url.unwrap_or_default(),
                duration_ms: u.duration_ms.unwrap_or(0),
            })
        },
        status: if empty {
            PlaybackStatus::Stopped
        } else if u.playing.unwrap_or(true) {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        },
        position_ms: u.position_ms.unwrap_or(0),
        playback_rate,
        progressing: u.progressing.unwrap_or(true),
        source_position_ms: None,
        source: provider,
        updated_at_ms: now_ms(),
    };
    // Evict long-dead tabs so page reloads don't accumulate snapshots.
    s.tabs
        .retain(|_, t| t.received_at.elapsed() < Duration::from_secs(60));
    s.tabs.insert(
        key,
        TabState {
            np,
            received_at: Instant::now(),
            video_id,
        },
    );
}

fn spawn_server(shared: Arc<Mutex<Shared>>, port: u16) -> Arc<AtomicUsize> {
    let active = Arc::new(AtomicUsize::new(0));
    let active_accept = Arc::clone(&active);
    std::thread::spawn(move || {
        let active = active_accept;
        let mut backoff = Duration::from_millis(250);
        loop {
            let listener = match TcpListener::bind(("127.0.0.1", port)) {
                Ok(l) => l,
                Err(_) => {
                    // Another process may be holding the bridge port only
                    // transiently (for example during overlapping launches).
                    // Keep retrying instead of leaving browser playback offline
                    // until the whole app is restarted.
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
            };
            backoff = Duration::from_millis(250);
            for stream in listener.incoming().flatten() {
                if active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                    let mut stream = stream;
                    write_response(&mut stream, 429, "{\"commands\":[]}");
                    continue;
                }
                active.fetch_add(1, Ordering::Relaxed);
                // One thread per connection: a slow or stalled tab must not
                // starve the others' reports and command polling.
                let shared = Arc::clone(&shared);
                let active_worker = Arc::clone(&active);
                let spawned = std::thread::Builder::new().spawn(move || {
                    let _guard = ConnectionGuard(active_worker);
                    handle(stream, &shared);
                });
                if spawned.is_err() {
                    active.fetch_sub(1, Ordering::Relaxed);
                }
            }
        }
    });
    active
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn bridge_request_authorized(head: &str) -> bool {
    // DNS-rebinding defense: even same-origin browser requests carry the
    // rebound site's Host, while the extension endpoint is hardcoded to the
    // loopback literal. Requiring that literal also blocks requests routed
    // through a local hostname alias.
    let loopback_host = header_value(head, "host").is_some_and(|host| {
        host.strip_prefix("127.0.0.1:")
            .and_then(|port| port.parse::<u16>().ok())
            == Some(PORT)
    });
    if !loopback_host {
        return false;
    }
    let extension_origin = header_value(head, "origin").is_some_and(|origin| {
        origin.starts_with("chrome-extension://")
            || origin.starts_with("moz-extension://")
            || origin.starts_with("safari-web-extension://")
    });
    header_value(head, "x-noctbeat-bridge") == Some("1") || extension_origin
}

fn handle(mut stream: std::net::TcpStream, shared: &Arc<Mutex<Shared>>) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let header_deadline = Instant::now() + HEADER_TIMEOUT;
    let header_end = loop {
        let Some(n) = read_chunk(&mut stream, &mut chunk, header_deadline) else {
            return;
        };
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_HEAD {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    if head.starts_with("OPTIONS") {
        write_response(&mut stream, 204, "{}");
        return;
    }
    // CSRF defense-in-depth: a website can simple-POST arbitrary JSON as
    // text/plain, and relying on every browser always sending Origin is not
    // enough. Accept either an unforgeable extension Origin (compatible with
    // already-installed bridges) or the newer custom header emitted by the
    // background worker. Websites cannot add that custom header without a
    // preflight, and this endpoint deliberately does not allow it below;
    // requests with no trustworthy marker — including no-Origin simple POSTs
    // from websites — are rejected.
    if !bridge_request_authorized(&head) {
        write_response(&mut stream, 403, "{\"commands\":[]}");
        return;
    }
    let content_len = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")?
                .trim()
                .parse::<usize>()
                .ok()
        })
        .unwrap_or(0);
    if content_len > MAX_BODY {
        write_response(&mut stream, 400, "{\"commands\":[]}");
        return;
    }
    let mut body = buf[header_end..].to_vec();
    let body_deadline = Instant::now() + BODY_TIMEOUT;
    while body.len() < content_len {
        let Some(n) = read_chunk(&mut stream, &mut chunk, body_deadline) else {
            return;
        };
        body.extend_from_slice(&chunk[..n]);
    }
    let resp = match serde_json::from_slice::<Update>(&body) {
        Ok(u) => {
            let mut s = shared.lock().unwrap();
            let key = tab_key(&u);
            apply_update(&mut s, u);
            // Only the active tab may drain the command queue — an idle
            // tab's POST must not steal controls meant for the playing one.
            let is_active = s.active().map(|(k, _)| k == &key).unwrap_or(false);
            let cmds: Vec<&'static str> = if is_active {
                std::mem::take(&mut s.commands)
                    .into_iter()
                    .map(|c| match c {
                        Control::PlayPause => "play-pause",
                        Control::Next => "next",
                        Control::Previous => "previous",
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let source = s
                .tabs
                .get(&key)
                .map(|t| t.np.source.clone())
                .unwrap_or_default();
            let play = take_play(&mut s, &source);
            serde_json::json!({ "commands": cmds, "play": play.map(|q| serde_json::json!({ "query": q })) })
                .to_string()
        }
        Err(_) => "{\"commands\":[]}".into(),
    };
    write_response(&mut stream, 200, &resp);
}

/// Hand the pending tab play to a tab of the requested provider (any tab of
/// it, playing or idle) and drop it once expired.
fn take_play(s: &mut Shared, source: &str) -> Option<String> {
    let (provider, _, at) = s.play.as_ref()?;
    if at.elapsed() > PLAY_TTL {
        s.play = None;
        return None;
    }
    if provider_id(source) != provider {
        return None;
    }
    s.play.take().map(|(_, q, _)| q)
}

fn write_response(stream: &mut std::net::TcpStream, code: u16, body: &str) {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: content-type\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn header_values_are_case_insensitive_and_trimmed() {
        let head = "POST /now-playing HTTP/1.1\r\nX-Noctbeat-Bridge: 1\r\nOrigin: chrome-extension://abc\r\n\r\n";
        assert_eq!(header_value(head, "x-noctbeat-bridge"), Some("1"));
        assert_eq!(header_value(head, "ORIGIN"), Some("chrome-extension://abc"));
        assert_eq!(header_value(head, "missing"), None);
    }

    #[test]
    fn bridge_requests_require_a_trusted_marker() {
        let post = |host: &str, headers: &str| {
            format!("POST /now-playing HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n")
        };
        let loopback = "127.0.0.1:17893";
        assert!(bridge_request_authorized(&post(
            loopback,
            "X-Noctbeat-Bridge: 1"
        )));
        assert!(bridge_request_authorized(&post(
            loopback,
            "Origin: chrome-extension://abc"
        )));
        assert!(bridge_request_authorized(&post(
            loopback,
            "Origin: moz-extension://abc"
        )));
        assert!(bridge_request_authorized(&post(
            loopback,
            "Origin: safari-web-extension://abc"
        )));
        assert!(!bridge_request_authorized(&post(
            loopback,
            "Origin: https://evil.example"
        )));
        assert!(!bridge_request_authorized(&post(
            loopback,
            "X-Noctbeat-Bridge: yes"
        )));
        assert!(!bridge_request_authorized(&post(loopback, "")));
    }

    #[test]
    fn bridge_requests_reject_dns_rebinding_hosts() {
        let post = |host: &str| {
            format!("POST /now-playing HTTP/1.1\r\nHost: {host}\r\nX-Noctbeat-Bridge: 1\r\n\r\n")
        };
        assert!(bridge_request_authorized(&post("127.0.0.1:17893")));
        assert!(!bridge_request_authorized(&post("evil.example:17893")));
        assert!(!bridge_request_authorized(&post("localhost:17893")));
        assert!(!bridge_request_authorized(&post("127.0.0.1:80")));
        assert!(!bridge_request_authorized(
            "POST /now-playing HTTP/1.1\r\nX-Noctbeat-Bridge: 1\r\n\r\n"
        ));
    }

    fn os_now_playing(position_ms: u64, status: PlaybackStatus) -> NowPlaying {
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
            source_position_ms: None,
            source: "osascript".into(),
            updated_at_ms: 1_000,
        }
    }

    #[test]
    fn fallback_cache_preserves_reported_paused_position() {
        let cached = os_now_playing(1_000, PlaybackStatus::Paused);
        let mut src = BrowserSource {
            shared: Arc::new(Mutex::new(Shared::default())),
            fallback: Box::new(CountingSource {
                calls: Arc::new(Mutex::new(0)),
                status: PlaybackStatus::Paused,
            }),
            fallback_cache: Some((Instant::now(), cached)),
        };
        let out = src.poll_fallback().unwrap();
        assert_eq!(out.position_ms, 1_000);
        assert_eq!(out.source_position_ms, Some(1_000));
    }

    struct CountingSource {
        calls: Arc<Mutex<usize>>,
        status: PlaybackStatus,
    }

    impl NowPlayingSource for CountingSource {
        fn name(&self) -> &'static str {
            "counting"
        }

        fn poll(&mut self) -> Result<NowPlaying, MediaError> {
            *self.calls.lock().unwrap() += 1;
            Ok(os_now_playing(1_000, self.status))
        }

        fn control(&mut self, _cmd: Control) -> Result<(), MediaError> {
            Err(MediaError::Control("unsupported".into()))
        }
    }

    #[test]
    fn fallback_poll_reuses_reports_inside_cache_window() {
        let calls = Arc::new(Mutex::new(0));
        let mut src = BrowserSource {
            shared: Arc::new(Mutex::new(Shared::default())),
            fallback: Box::new(CountingSource {
                calls: Arc::clone(&calls),
                status: PlaybackStatus::Paused,
            }),
            fallback_cache: None,
        };
        src.poll_fallback().unwrap();
        src.poll_fallback().unwrap();
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn fallback_uncached_poll_bypasses_idle_cache_window() {
        let calls = Arc::new(Mutex::new(0));
        let mut src = BrowserSource {
            shared: Arc::new(Mutex::new(Shared::default())),
            fallback: Box::new(CountingSource {
                calls: Arc::clone(&calls),
                status: PlaybackStatus::Paused,
            }),
            fallback_cache: None,
        };
        src.poll_uncached().unwrap();
        src.poll_uncached().unwrap();
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn fallback_poll_does_not_cache_active_playback() {
        let calls = Arc::new(Mutex::new(0));
        let mut src = BrowserSource {
            shared: Arc::new(Mutex::new(Shared::default())),
            fallback: Box::new(CountingSource {
                calls: Arc::clone(&calls),
                status: PlaybackStatus::Playing,
            }),
            fallback_cache: None,
        };
        src.poll_fallback().unwrap();
        src.poll_fallback().unwrap();
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn youtube_video_ids() {
        let id = |u: &str| youtube_video_id(u);
        assert_eq!(
            id("https://www.youtube.com/watch?v=mzB1VGEGcSU").as_deref(),
            Some("mzB1VGEGcSU")
        );
        assert_eq!(
            id("https://music.youtube.com/watch?list=x&v=abc_-1#t").as_deref(),
            Some("abc_-1")
        );
        assert_eq!(id("https://www.youtube.com/results?search_query=a"), None);
        assert_eq!(id("https://evil.com/watch?v=abc"), None);
        assert_eq!(id("https://notyoutube.com/watch?v=abc"), None);
        assert_eq!(id("https://www.youtube.com/watch?v=a\"b"), None);
    }

    fn empty_shared() -> Shared {
        Shared::default()
    }

    fn update(provider: &str, title: &str, playing: bool) -> Update {
        Update {
            tab_id: Some(format!("tab-{provider}-{title}")),
            provider: Some(provider.into()),
            title: Some(title.into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            artwork_url: Some("https://i/art.jpg".into()),
            duration_ms: Some(200_000),
            position_ms: Some(1_000),
            playback_rate: Some(1.0),
            playing: Some(playing),
            progressing: None,
            ended_at: None,
            url: None,
        }
    }

    #[test]
    fn update_produces_track() {
        let mut s = empty_shared();
        apply_update(&mut s, update("open.spotify.com", "Song", true));
        let (_, t) = s.active().unwrap();
        assert_eq!(t.np.source, "open.spotify.com");
        assert_eq!(
            t.np.track.as_ref().unwrap().id,
            "open.spotify.com:Artist:Song"
        );
        assert_eq!(t.np.status, PlaybackStatus::Playing);
    }

    #[test]
    fn natural_end_latch_tracks_the_freshest_end() {
        let mut s = empty_shared();
        assert_eq!(s.last_end_at_ms, 0);
        let mut u = update("youtube.com", "Song", false);
        u.ended_at = Some(1_000);
        apply_update(&mut s, u);
        assert_eq!(s.last_end_at_ms, 1_000);
        // An older latch value never rewinds the freshest end.
        let mut older = update("youtube.com", "Song", false);
        older.ended_at = Some(500);
        apply_update(&mut s, older);
        assert_eq!(s.last_end_at_ms, 1_000);
    }

    #[test]
    fn playing_position_extrapolates_from_report_age() {
        let mut s = empty_shared();
        apply_update(&mut s, update("open.spotify.com", "Song", true));
        let (_, t) = s.active().unwrap();
        let later = t.received_at + Duration::from_millis(1_500);
        let np = extrapolated_tab_np(t, later);
        assert_eq!(np.position_ms, 2_500);
    }

    #[test]
    fn playback_rate_scales_position_extrapolation() {
        let mut s = empty_shared();
        let mut u = update("youtube.com", "Half speed", true);
        u.playback_rate = Some(0.5);
        apply_update(&mut s, u);
        let (_, t) = s.active().unwrap();
        let later = t.received_at + Duration::from_millis(1_500);
        let np = extrapolated_tab_np(t, later);
        assert_eq!(np.position_ms, 1_750);
        assert_eq!(np.playback_rate, 0.5);
    }

    #[test]
    fn fast_playback_extrapolates_at_media_rate() {
        let mut s = empty_shared();
        let mut u = update("youtube.com", "Fast", true);
        u.playback_rate = Some(2.0);
        apply_update(&mut s, u);
        let (_, t) = s.active().unwrap();
        let later = t.received_at + Duration::from_millis(1_500);
        let np = extrapolated_tab_np(t, later);
        assert_eq!(np.position_ms, 4_000);
    }

    #[test]
    fn invalid_playback_rate_falls_back_to_normal_speed() {
        let mut s = empty_shared();
        let mut u = update("youtube.com", "Bad rate", true);
        u.playback_rate = Some(f32::NAN);
        apply_update(&mut s, u);
        let (_, t) = s.active().unwrap();
        assert_eq!(t.np.playback_rate, 1.0);
    }

    #[test]
    fn buffering_playing_position_does_not_extrapolate() {
        let mut s = empty_shared();
        let mut u = update("youtube.com", "Buffering", true);
        u.progressing = Some(false);
        apply_update(&mut s, u);
        let (_, t) = s.active().unwrap();
        let later = t.received_at + Duration::from_millis(1_500);
        let np = extrapolated_tab_np(t, later);
        assert_eq!(np.position_ms, 1_000);
        assert!(!np.progressing);
    }

    #[test]
    fn paused_position_does_not_extrapolate() {
        let mut s = empty_shared();
        apply_update(&mut s, update("open.spotify.com", "Song", false));
        let (_, t) = s.active().unwrap();
        let later = t.received_at + Duration::from_millis(1_500);
        let np = extrapolated_tab_np(t, later);
        assert_eq!(np.position_ms, 1_000);
    }

    #[test]
    fn playing_tab_beats_idle_tab() {
        let mut s = empty_shared();
        apply_update(&mut s, update("open.spotify.com", "Loud", true));
        apply_update(&mut s, update("soundcloud.com", "Quiet", false));
        let (_, t) = s.active().unwrap();
        assert_eq!(t.np.source, "open.spotify.com");
    }

    #[test]
    fn stale_tab_loses_to_fresh_idle_tab() {
        let mut s = empty_shared();
        apply_update(&mut s, update("open.spotify.com", "Old", true));
        // age the playing tab beyond the staleness window
        s.tabs
            .get_mut("tab-open.spotify.com-Old")
            .unwrap()
            .received_at = Instant::now() - STALE - Duration::from_secs(1);
        apply_update(&mut s, update("soundcloud.com", "Fresh", false));
        let (_, t) = s.active().unwrap();
        assert_eq!(t.np.source, "soundcloud.com");
    }

    #[test]
    fn commands_drain() {
        let mut s = empty_shared();
        s.commands.push(Control::Next);
        let cmds: Vec<Control> = std::mem::take(&mut s.commands);
        assert_eq!(cmds, vec![Control::Next]);
    }

    fn connect_ready(port: u16) -> std::net::TcpStream {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                return stream;
            }
            assert!(Instant::now() < deadline, "bridge did not start listening");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn post_empty(port: u16) -> String {
        let mut stream = connect_ready(port);
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let body = "{}";
        write!(
            stream,
            "POST /now-playing HTTP/1.1\r\nHost: 127.0.0.1:17893\r\nX-Noctbeat-Bridge: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        read_response(&mut stream)
    }

    fn read_response(stream: &mut std::net::TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    }

    // Over-cap rejections are written before the server parses HTTP. Reading
    // without sending a request verifies that explicit response without racing
    // client bytes against the server's close; unread bytes can legitimately
    // turn the close into a TCP reset even though the rejection worked.
    fn reject_response(port: u16) -> String {
        let mut stream = connect_ready(port);
        read_response(&mut stream)
    }

    #[test]
    fn bridge_connection_cap_rejects_overflow_and_recovers() {
        let blocker = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = blocker.local_addr().unwrap().port();
        drop(blocker);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let active = spawn_server(shared, port);
        let mut idle = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            idle.push(connect_ready(port));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::Relaxed) < MAX_CONNECTIONS {
            assert!(
                Instant::now() < deadline,
                "bridge did not accept idle connections"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(
            reject_response(port).starts_with("HTTP/1.1 429 Too Many Requests"),
            "overflow connection must be rejected"
        );

        drop(idle.pop());
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            assert!(
                Instant::now() < deadline,
                "closed connection did not free its slot"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let recovered = post_empty(port);
        assert!(
            recovered.starts_with("HTTP/1.1 200 OK"),
            "bridge must recover once a slot frees, got {recovered:?}"
        );
    }

    #[test]
    fn bridge_slow_header_drip_uses_absolute_deadline() {
        let blocker = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = blocker.local_addr().unwrap().port();
        drop(blocker);
        let shared = Arc::new(Mutex::new(Shared::default()));
        spawn_server(shared, port);
        let mut stream = connect_ready(port);
        stream
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        stream.write_all(b"POST /slow").unwrap();
        let started = Instant::now();
        let mut writer = stream.try_clone().unwrap();
        std::thread::spawn(move || {
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(400));
                if writer.write_all(b"x").is_err() {
                    break;
                }
            }
        });
        loop {
            let mut byte = [0u8; 1];
            match stream.read(&mut byte) {
                Ok(0) => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Ok(_) | Err(_) => break,
            }
            assert!(
                started.elapsed() < Duration::from_secs(4),
                "slow drip connection was not closed"
            );
        }
        assert!(
            started.elapsed() < Duration::from_millis(3_500),
            "per-read timeouts must not keep resetting forever: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn bridge_server_recovers_when_port_becomes_available() {
        let blocker = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = blocker.local_addr().unwrap().port();
        let shared = Arc::new(Mutex::new(Shared::default()));
        spawn_server(shared, port);
        std::thread::sleep(Duration::from_millis(300));
        drop(blocker);

        let deadline = Instant::now() + Duration::from_secs(2);
        let connected = loop {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        assert!(connected);
    }

    #[test]
    fn tab_play_goes_only_to_matching_provider() {
        let mut s = Shared {
            play: Some(("spotify".into(), "juice wrld".into(), Instant::now())),
            ..Default::default()
        };
        assert_eq!(take_play(&mut s, "music.youtube.com"), None);
        assert_eq!(
            take_play(&mut s, "open.spotify.com").as_deref(),
            Some("juice wrld")
        );
        assert_eq!(take_play(&mut s, "open.spotify.com"), None);
        assert_eq!(provider_id("www.youtube.com"), "youtube");
    }
}
