//! Listen Along: host/follower sync. A host publishes its Now Playing
//! snapshot; followers poll it and mirror transport state (track,
//! position, play/pause) against their own local library.
//!
//! Two transports share the same Broadcast payload:
//! - LAN: `Host` serves `GET /<key>` on `0.0.0.0:LISTEN_PORT` when free
//!   (falling back to an ephemeral port); followers join `ip:port/<key>`
//!   (raw TCP, no DNS/TLS needed).
//! - WAN: `RelayHost` POSTs to `<relay>/<key>` on a `relay::Relay` room
//!   store; followers join the `https://relay/<key>` URL via ureq.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::media::{now_ms, sanitize_playback_rate, NowPlaying, PlaybackStatus, Track};
use crate::net::{find, read_chunk};

pub const LISTEN_PORT: u16 = 17894;
/// Default public relay for "Host web" — override with `NOCTBEAT_RELAY`.
pub const DEFAULT_RELAY: &str = "https://noctbeat-relay.onrender.com";
const MAX_BODY: usize = 32 * 1024;
/// A peer that fetched /state within this window counts as listening.
const PEER_FRESH: Duration = Duration::from_secs(15);
/// Random listener IDs are client-supplied, so cap tracked identities just
/// like the relay does; otherwise one hostile peer could grow memory forever.
const MAX_PEERS: usize = 256;
/// LAN state requests are small header-only GETs. Cap incomplete headers and
/// live connection threads so a hostile LAN client cannot exhaust the host.
const MAX_HEAD: usize = 4 * 1024;
const MAX_CONNECTIONS: usize = 32;
/// One LAN machine normally needs one follower connection at a time, but
/// keep headroom for a second profile and reconnect overlap. The global cap
/// alone would let one unauthenticated peer occupy every worker slot.
const MAX_CONNECTIONS_PER_IP: usize = 8;
const HEADER_TIMEOUT: Duration = Duration::from_secs(2);
/// Position error above which the follower hard-seeks to the host.
pub const DRIFT_MS: u64 = 1_500;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Broadcast {
    /// Host display name shown to followers.
    pub host: String,
    /// Display names of listeners seen recently. Empty for older hosts and
    /// for listeners who have not chosen a name.
    #[serde(default)]
    pub listeners: Vec<String>,
    pub np: NowPlaying,
    /// Host wall clock when the snapshot was taken.
    pub sent_at_ms: u64,
    /// Monotonic per host session; followers ignore replays if needed.
    pub seq: u64,
    /// When the follower received it — set client-side, not serialized.
    #[serde(skip)]
    pub received_at: Option<std::time::Instant>,
}

impl Broadcast {
    /// Host position extrapolated to "now" on the follower.
    pub fn position_ms(&self) -> u64 {
        let mut pos = self.np.position_ms;
        if self.np.status == PlaybackStatus::Playing && self.np.progressing {
            if let Some(t) = self.received_at {
                let rate = sanitize_playback_rate(self.np.playback_rate);
                pos += (t.elapsed().as_millis() as f32 * rate).round() as u64;
            }
        }
        if let Some(tr) = &self.np.track {
            if tr.duration_ms > 0 {
                pos = pos.min(tr.duration_ms);
            }
        }
        pos
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListenConnection {
    Connected,
    Reconnecting,
    Lost,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenStatus {
    pub hosting: bool,
    /// Address followers should join, e.g. `http://192.168.1.20:17894`.
    pub host_addr: Option<String>,
    /// Session bearer token embedded in `host_addr`. WAN sessions use a
    /// short typeable code; LAN sessions keep a longer local token.
    pub host_key: Option<String>,
    /// `lan` or `web` while hosting — the UI presents web keys as codes.
    pub host_transport: Option<String>,
    pub host_name: Option<String>,
    /// Peers seen fetching state recently (host side).
    pub peers: usize,
    /// Display names of recent listeners who chose to share one.
    pub peer_names: Vec<String>,
    /// Address this client follows (follower side).
    pub following: Option<String>,
    /// Last host snapshot couldn't be matched in the local library.
    pub missing_track: Option<String>,
    /// Live/reconnecting/lost health of the active host or follow session.
    pub connection: Option<ListenConnection>,
    pub last_error: Option<String>,
}

struct HostShared {
    np: Option<NowPlaying>,
    host_name: String,
    /// Session token the share URL carries; /state rejects requests that
    /// don't present it.
    key: String,
    seq: u64,
    peers: HashMap<String, PeerSeen>,
}

#[derive(Debug, Clone)]
struct PeerSeen {
    name: Option<String>,
    seen: Instant,
}

fn snapshot_dirty(old: &NowPlaying, new: &NowPlaying) -> bool {
    old.source != new.source
        || old.track != new.track
        || old.status != new.status
        || old.position_ms != new.position_ms
        || old.playback_rate != new.playback_rate
        || old.progressing != new.progressing
}

fn publish_shared(shared: &Arc<Mutex<HostShared>>, np: &NowPlaying) {
    let mut np = np.clone();
    if let Some(t) = np.track.as_mut() {
        t.id = format!("{}:{}:{}", np.source, t.artist, t.title);
        if !t.artwork_url.starts_with("http") {
            t.artwork_url.clear();
        }
    }
    let mut s = shared.lock().unwrap();
    let dirty =
        s.np.as_ref()
            .map(|old| snapshot_dirty(old, &np))
            .unwrap_or(true);
    if dirty {
        s.seq += 1;
    }
    s.np = Some(np);
}

fn fresh_peer_names(peers: &HashMap<String, PeerSeen>) -> Vec<String> {
    let mut names: Vec<String> = peers
        .values()
        .filter(|p| p.seen.elapsed() < PEER_FRESH)
        .filter_map(|p| p.name.clone())
        .collect();
    names.sort();
    names.truncate(32);
    names
}

/// 16-hex-char session token — keeps casual LAN readers/forgers out of the
/// state endpoint (an active on-path MITM still needs TLS: roadmap).
fn session_key() -> String {
    let mut b = [0u8; 8];
    // CSPRNG on every desktop platform — guessing a web session link must
    // not reduce to timestamp+pid arithmetic.
    if getrandom::getrandom(&mut b).is_ok()
        || std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .is_ok()
    {
        return b.iter().map(|x| format!("{x:02x}")).collect();
    }
    format!("{:016x}", now_ms() ^ ((std::process::id() as u64) << 32))
}

/// Unambiguous alphabet for codes people read aloud or type on a phone:
/// no I/O and no 0/1. 8 chars × 32 symbols is 40 bits — enough for a
/// temporary room while staying practical to read aloud or type.
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const SESSION_CODE_LEN: usize = 8;

fn session_code() -> String {
    let mut b = [0u8; SESSION_CODE_LEN];
    if getrandom::getrandom(&mut b).is_err() {
        // Last-resort fallback when OS randomness is unavailable: still
        // emit a valid alphabet-only room code rather than panicking.
        let seed = now_ms() ^ ((std::process::id() as u64) << 32);
        return (0..SESSION_CODE_LEN)
            .map(|i| CODE_ALPHABET[((seed >> (i * 5)) & 31) as usize] as char)
            .collect();
    }
    b.iter()
        .map(|x| CODE_ALPHABET[(x % 32) as usize] as char)
        .collect()
}

/// Normalize a typed/pasted listen code. Accepts lowercase and optional
/// spaces/hyphens so `abcd-efgh` and `ABCD EF GH` all join the same room.
pub fn normalize_session_code(input: &str) -> Option<String> {
    let compact: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if compact.len() != SESSION_CODE_LEN || !compact.bytes().all(|b| CODE_ALPHABET.contains(&b)) {
        return None;
    }
    Some(compact)
}

/// Normalize an optional listener display name. The cap is in UTF-16 units
/// to match the browser input's maxLength across BMP and surrogate pairs.
pub fn clean_listener_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut units = 0;
    let mut end = 0;
    for (idx, ch) in trimmed.char_indices() {
        let len = ch.len_utf16();
        if units + len > 32 {
            break;
        }
        units += len;
        end = idx + ch.len_utf8();
    }
    Some(trimmed[..end].to_string())
}

/// Display names travel in HTTP headers as lowercase hex-encoded UTF-8.
/// That keeps Unicode names valid even in raw TCP/HTTP implementations that
/// only permit ASCII header values.
pub(crate) fn encode_listener_name(name: &str) -> Option<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let name = clean_listener_name(name)?;
    let mut out = String::with_capacity(name.len() * 2);
    for b in name.as_bytes() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    Some(out)
}

/// Random per-join listener identity. It lets two friends behind the same
/// NAT/IP both count and appear by name; the value stays ASCII hex so it is
/// safe as a plain HTTP header.
fn listener_id() -> String {
    session_key()
}

pub(crate) fn clean_listener_id(value: &str) -> Option<String> {
    let value = value.trim();
    if !(8..=32).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

pub(crate) fn decode_listener_name(encoded: &str) -> Option<String> {
    // 32 UTF-16 units are at most 96 UTF-8 bytes; reject larger hostile or
    // malformed headers before allocating/decoding them.
    if encoded.len() > 192 || !encoded.len().is_multiple_of(2) {
        return None;
    }
    let byte = |pair: &str| -> Option<u8> {
        let high = pair.as_bytes()[0];
        let low = pair.as_bytes()[1];
        let value = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        Some((value(high)? << 4) | value(low)?)
    };
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().chunks(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(byte(pair)?);
    }
    let decoded = String::from_utf8(bytes).ok()?;
    clean_listener_name(&decoded)
}

pub struct Host {
    shared: Arc<Mutex<HostShared>>,
    alive: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    /// Our LAN address as `ip:port`; None when no non-loopback interface
    /// was discovered (isolated setups share it by hand).
    pub addr: Option<String>,
    /// Session token — followers joining without it get 403.
    pub key: String,
    /// Actual bound TCP port (useful when port 0 requested an ephemeral one).
    pub port: u16,
}

impl Host {
    /// Start on the well-known LAN port, or an ephemeral one when another
    /// process already occupies it. The share URL always carries the actual
    /// bound port, so followers do not need the port to be predictable.
    pub fn start_preferred(host_name: impl Into<String>) -> Option<Self> {
        let host_name = host_name.into();
        Self::start(host_name.clone(), LISTEN_PORT).or_else(|| Self::start(host_name, 0))
    }

    /// Start serving `GET /<key>` on `0.0.0.0:port`. None if the bind fails.
    pub fn start(host_name: impl Into<String>, port: u16) -> Option<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port)).ok()?;
        let bound_port = listener.local_addr().ok()?.port();
        listener.set_nonblocking(true).ok()?;
        let shared = Arc::new(Mutex::new(HostShared {
            np: None,
            host_name: host_name.into(),
            key: session_key(),
            seq: 0,
            peers: HashMap::new(),
        }));
        let alive = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(0));
        let active_by_ip = Arc::new(Mutex::new(HashMap::new()));
        let s = Arc::clone(&shared);
        let a = Arc::clone(&alive);
        let act = Arc::clone(&active);
        let act_ip = Arc::clone(&active_by_ip);
        std::thread::spawn(move || {
            while a.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        // Accepted sockets inherit nonblocking mode on some
                        // platforms; worker reads need blocking mode plus the
                        // absolute deadline enforced by serve_state.
                        if stream.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let ip = peer.ip().to_string();
                        if !admit_connection(&act, &act_ip, &ip) {
                            let mut stream = stream;
                            write_empty_response(&mut stream, 429, "Too Many Requests");
                            continue;
                        }
                        // Per-connection thread: an idle client that never
                        // finishes its request must not stall other peers.
                        let s2 = Arc::clone(&s);
                        let act2 = Arc::clone(&act);
                        let act_ip2 = Arc::clone(&act_ip);
                        let worker_ip = ip.clone();
                        let spawned = std::thread::Builder::new().spawn(move || {
                            let _guard = LanConnectionGuard {
                                active: act2,
                                active_by_ip: act_ip2,
                                ip: worker_ip.clone(),
                            };
                            serve_state(stream, &s2, worker_ip);
                        });
                        if spawned.is_err() {
                            release_connection(&act, &act_ip, &ip);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(80));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(80)),
                }
            }
        });
        let addr = lan_ip().map(|ip| format!("{ip}:{bound_port}"));
        let key = shared.lock().unwrap().key.clone();
        Some(Self {
            shared,
            alive,
            active,
            addr,
            key,
            port: bound_port,
        })
    }

    /// `http://ip:port/<key>` — the string friends paste to join.
    pub fn share_url(&self) -> Option<String> {
        self.addr
            .as_ref()
            .map(|a| format!("http://{a}/{}", self.key))
    }

    /// Publish the latest now-playing snapshot for followers. Local file
    /// paths (track ids, cache artwork) are stripped before broadcast.
    pub fn publish(&self, np: &NowPlaying) {
        publish_shared(&self.shared, np);
    }

    /// How many distinct peers fetched state recently.
    pub fn peers(&self) -> usize {
        let s = self.shared.lock().unwrap();
        s.peers
            .values()
            .filter(|p| p.seen.elapsed() < PEER_FRESH)
            .count()
    }

    /// Names of recent listeners who chose to share one.
    pub fn peer_names(&self) -> Vec<String> {
        fresh_peer_names(&self.shared.lock().unwrap().peers)
    }

    /// Display name followers see.
    pub fn name(&self) -> String {
        self.shared.lock().unwrap().host_name.clone()
    }

    /// Live connection count (diagnostics/tests).
    pub fn active_connections(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

fn admit_connection(
    active: &AtomicUsize,
    active_by_ip: &Mutex<HashMap<String, usize>>,
    ip: &str,
) -> bool {
    if active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
        return false;
    }
    let mut by_ip = active_by_ip.lock().unwrap();
    if by_ip.get(ip).copied().unwrap_or(0) >= MAX_CONNECTIONS_PER_IP {
        return false;
    }
    active.fetch_add(1, Ordering::Relaxed);
    *by_ip.entry(ip.to_string()).or_insert(0) += 1;
    true
}

fn release_connection(
    active: &AtomicUsize,
    active_by_ip: &Mutex<HashMap<String, usize>>,
    ip: &str,
) {
    active.fetch_sub(1, Ordering::Relaxed);
    let mut by_ip = active_by_ip.lock().unwrap();
    if let Some(count) = by_ip.get_mut(ip) {
        *count -= 1;
        if *count == 0 {
            by_ip.remove(ip);
        }
    }
}

struct LanConnectionGuard {
    active: Arc<AtomicUsize>,
    active_by_ip: Arc<Mutex<HashMap<String, usize>>>,
    ip: String,
}

impl Drop for LanConnectionGuard {
    fn drop(&mut self) {
        release_connection(&self.active, &self.active_by_ip, &self.ip);
    }
}

fn record_peer(shared: &Arc<Mutex<HostShared>>, ip: String, name: Option<String>) {
    let mut s = shared.lock().unwrap();
    s.peers
        .retain(|_, p| p.seen.elapsed() < Duration::from_secs(120));
    if s.peers.len() < MAX_PEERS || s.peers.contains_key(&ip) {
        s.peers.insert(
            ip,
            PeerSeen {
                name,
                seen: Instant::now(),
            },
        );
    }
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn write_empty_response(stream: &mut TcpStream, code: u16, reason: &str) {
    let _ = stream.write_all(
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    );
}

fn serve_state(mut stream: TcpStream, shared: &Arc<Mutex<HostShared>>, ip: String) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    // Consume the complete request head; only `GET /<key>` is served. The
    // absolute deadline keeps a byte-at-a-time LAN client from occupying a
    // worker indefinitely by resetting per-read timeouts.
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let deadline = Instant::now() + HEADER_TIMEOUT;
    let head_end = loop {
        let Some(n) = read_chunk(&mut stream, &mut chunk, deadline) else {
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
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let path = head.split_whitespace().nth(1).unwrap_or("");
    let key = shared.lock().unwrap().key.clone();
    if path != format!("/{key}") {
        write_empty_response(&mut stream, 403, "Forbidden");
        return;
    }
    let listener_name = header_value(&head, "x-listener-name").and_then(decode_listener_name);
    let peer_key = header_value(&head, "x-listener-id")
        .and_then(clean_listener_id)
        .unwrap_or(ip);
    record_peer(shared, peer_key, listener_name);
    let body = {
        let s = shared.lock().unwrap();
        match &s.np {
            Some(np) => serde_json::to_string(&Broadcast {
                host: s.host_name.clone(),
                listeners: fresh_peer_names(&s.peers),
                np: np.clone(),
                sent_at_ms: now_ms(),
                seq: s.seq,
                received_at: None,
            })
            .unwrap_or_else(|_| "null".into()),
            None => "null".into(),
        }
    };
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

/// The local LAN address, best-effort: a UDP "connect" picks the outbound
/// interface without sending traffic. The broadcast/multicast fallbacks
/// cover interfaces on isolated LANs with no default route.
pub fn lan_ip() -> Option<String> {
    for target in ["192.0.2.1:80", "255.255.255.255:80", "224.0.0.1:80"] {
        let Ok(sock) = std::net::UdpSocket::bind(("0.0.0.0", 0)) else {
            continue;
        };
        if sock.connect(target).is_err() {
            continue;
        }
        if let Ok(a) = sock.local_addr() {
            if !a.ip().is_loopback() && !a.ip().is_unspecified() {
                return Some(a.ip().to_string());
            }
        }
    }
    None
}

/// A broadcast older than this no longer drives sync — the session is
/// gone, so the last snapshot must not keep controlling playback.
const FOLLOW_STALE: Duration = Duration::from_secs(4);

struct FollowShared {
    /// (When it arrived, what arrived). Expires via FOLLOW_STALE.
    latest: Option<(Instant, Broadcast)>,
    host_name: Option<String>,
    /// Last time the host itself was confirmed live, even if it had not
    /// published a track yet. Relay rooms use X-Room-Age-Ms for this.
    last_live: Option<Instant>,
    last_error: Option<String>,
    peer_names: Vec<String>,
}

struct FetchOutcome {
    broadcast: Option<Broadcast>,
    /// Whether the host/room is still live. A stale relay room can answer
    /// successfully while its host is already gone, so this is tracked
    /// separately from the transport succeeding.
    live: bool,
}

/// Polls a host's `/state` on a worker thread; the poller reads `latest()`.
pub struct Follower {
    shared: Arc<Mutex<FollowShared>>,
    alive: Arc<AtomicBool>,
    pub addr: String,
}

/// Where a follower fetches broadcasts. Full `http(s)` URLs — relay room
/// links and LAN share links alike — go through ureq (DNS, TLS); bare
/// `ip:port` keeps the raw-TCP path so URL-free joins still work offline.
enum Endpoint {
    Tcp { addr: String, key: Option<String> },
    Url(String),
}

impl Endpoint {
    fn parse(addr: &str) -> Self {
        let raw = addr.trim().trim_end_matches('/');
        if raw.starts_with("http://") || raw.starts_with("https://") {
            Self::Url(raw.to_string())
        } else if let Some(code) = normalize_session_code(raw) {
            Self::Url(format!("{DEFAULT_RELAY}/{code}"))
        } else {
            let (a, k) = normalize_addr(raw);
            Self::Tcp { addr: a, key: k }
        }
    }
    fn fetch(
        &self,
        listener_id: Option<&str>,
        listener_name: Option<&str>,
    ) -> Result<FetchOutcome, String> {
        match self {
            Self::Tcp { addr, key } => {
                fetch_broadcast(addr, key.as_deref(), listener_id, listener_name).map(|broadcast| {
                    FetchOutcome {
                        broadcast,
                        live: true,
                    }
                })
            }
            Self::Url(u) => fetch_broadcast_url(u, listener_id, listener_name),
        }
    }
    fn display(&self) -> String {
        match self {
            Self::Tcp { addr, .. } => addr.clone(),
            Self::Url(u) => u.clone(),
        }
    }
}

impl Follower {
    /// Join `addr` without sharing a display name.
    pub fn join(addr: &str) -> Result<Self, String> {
        Self::join_with_name(addr, None)
    }

    /// Join `addr` (`ip`, `ip:port`, a `http://ip:port/<key>` LAN share
    /// URL, or a `https://relay/<key>` room URL). `listener_name` is shared
    /// with the host and other listeners when present.
    /// Validates by fetching state once; Err means unreachable or bad key.
    pub fn join_with_name(addr: &str, listener_name: Option<&str>) -> Result<Self, String> {
        let ep = Endpoint::parse(addr);
        let shown = ep.display();
        let listener_name = listener_name.and_then(clean_listener_name);
        let listener_id = listener_id();
        // Probe without the display name: a typo or malicious link must not
        // receive it when the join ultimately fails. The random listener id
        // is safe to send here and keeps the validated follow-up poll from
        // counting the same listener twice.
        let outcome = ep
            .fetch(Some(&listener_id), None)
            .map_err(|e| format!("{shown}: {e}"))?;
        if !outcome.live {
            return Err(format!("{shown}: host is offline"));
        }
        let b = outcome.broadcast;
        let shared = Arc::new(Mutex::new(FollowShared {
            latest: b.clone().map(|b| (Instant::now(), b)),
            host_name: b.as_ref().map(|x| x.host.clone()),
            last_live: Some(Instant::now()),
            last_error: None,
            peer_names: b.map(|x| x.listeners).unwrap_or_default(),
        }));
        let alive = Arc::new(AtomicBool::new(true));
        let s = Arc::clone(&shared);
        let a = Arc::clone(&alive);
        std::thread::spawn(move || {
            while a.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(800));
                match ep.fetch(Some(&listener_id), listener_name.as_deref()) {
                    Ok(mut outcome) => {
                        let mut g = s.lock().unwrap();
                        g.last_error = None;
                        if outcome.live {
                            g.last_live = Some(Instant::now());
                        }
                        if let Some(b) = outcome.broadcast.take() {
                            g.host_name = Some(b.host.clone());
                            g.peer_names = b.listeners.clone();
                            g.latest = Some((Instant::now(), b));
                        }
                    }
                    Err(e) => s.lock().unwrap().last_error = Some(e),
                }
            }
        });
        Ok(Self {
            shared,
            alive,
            addr: shown,
        })
    }

    /// Latest host snapshot — None once it goes stale (session ended or
    /// host unreachable), so a dead session can't keep driving playback.
    pub fn latest(&self) -> Option<Broadcast> {
        self.shared
            .lock()
            .unwrap()
            .latest
            .as_ref()
            .filter(|(t, _)| t.elapsed() < FOLLOW_STALE)
            .map(|(_, b)| b.clone())
    }

    pub fn host_name(&self) -> Option<String> {
        self.shared.lock().unwrap().host_name.clone()
    }

    /// Names the host currently broadcast for recent listeners. Once the
    /// session is lost they are historical residue, not a live roster.
    pub fn peer_names(&self) -> Vec<String> {
        if self.connection() == ListenConnection::Lost {
            return Vec::new();
        }
        self.shared.lock().unwrap().peer_names.clone()
    }

    /// Follower health: fresh host heartbeats are connected; a short gap
    /// may recover, while a long silence means the session is effectively gone.
    pub fn connection(&self) -> ListenConnection {
        let last_live = self.shared.lock().unwrap().last_live;
        match last_live {
            Some(t) if t.elapsed() < FOLLOW_STALE => ListenConnection::Connected,
            Some(t) if t.elapsed() < Duration::from_secs(20) => ListenConnection::Reconnecting,
            _ => ListenConnection::Lost,
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.lock().unwrap().last_error.clone()
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// `GET <url>` through ureq — DNS, TLS and plain HTTP all handled. Used
/// for relay room URLs and for `http://…` share links alike.
fn fetch_broadcast_url(
    url: &str,
    listener_id: Option<&str>,
    listener_name: Option<&str>,
) -> Result<FetchOutcome, String> {
    let req = ureq::get(url).timeout(Duration::from_secs(4));
    let req = match listener_id.and_then(clean_listener_id) {
        Some(id) => req.set("X-Listener-Id", &id),
        None => req,
    };
    let req = match listener_name.and_then(encode_listener_name) {
        Some(encoded) => req.set("X-Listener-Name", &encoded),
        None => req,
    };
    let resp = req.call().map_err(|e| match e {
        ureq::Error::Status(403, _) => "bad session link".to_string(),
        ureq::Error::Status(404, _) => "room not found".to_string(),
        other => other.to_string(),
    })?;
    // Relays report how long ago the host last pushed; past the freshness
    // window the cached body is a dead session's leftover — treat it as no
    // broadcast and mark the host offline so the UI can show a lost session.
    let room_age_ms = resp
        .header("x-room-age-ms")
        .and_then(|v| v.parse::<u64>().ok());
    let live = room_age_ms
        .map(|age| age <= ROOM_PUSH_STALE_MS)
        .unwrap_or(true);
    if !live {
        return Ok(FetchOutcome {
            broadcast: None,
            live: false,
        });
    }
    let text = resp
        .into_string()
        .map_err(|_| "bad state payload".to_string())?;
    let mut b: Option<Broadcast> =
        serde_json::from_str(&text).map_err(|_| "bad state payload".to_string())?;
    if let Some(b) = b.as_mut() {
        // Relay bodies can be cached for a few seconds between host pushes.
        // Backdate receipt by the relay-reported room age so extrapolated
        // playback position starts at the push time, not the fetch time.
        b.received_at = Some(
            room_age_ms
                .and_then(|age| Instant::now().checked_sub(Duration::from_millis(age)))
                .unwrap_or_else(Instant::now),
        );
    }
    Ok(FetchOutcome {
        broadcast: b,
        live: true,
    })
}

/// A relay room untouched for longer than this is a dead host's cache —
/// live hosts push changes promptly and heartbeat at least every few seconds.
const ROOM_PUSH_STALE_MS: u64 = 8_000;

fn should_skip_relay_push(
    status: Option<PlaybackStatus>,
    seq: u64,
    posted_seq: u64,
    since_last_push: Duration,
) -> bool {
    // Playing bodies are time-sensitive: older followers treat every fetch as
    // freshly captured, so caching one for seconds makes them seek backwards.
    if status == Some(PlaybackStatus::Playing) {
        return false;
    }
    seq == posted_seq && since_last_push < Duration::from_secs(3)
}

/// WAN host: pushes each playing snapshot to `<relay>/<key>` on a
/// `relay::Relay` room store, with slower heartbeats while paused or idle.
/// Followers join the
/// share URL — the same path — so internet listeners work without port
/// forwarding.
pub struct RelayHost {
    shared: Arc<Mutex<HostShared>>,
    alive: Arc<AtomicBool>,
    peers: Arc<Mutex<usize>>,
    peer_names: Arc<Mutex<Vec<String>>>,
    last_error: Arc<Mutex<Option<String>>>,
    last_success: Arc<Mutex<Option<Instant>>>,
    last_error_since: Arc<Mutex<Option<Instant>>>,
    /// `http(s)://relay/<key>` — what friends paste to join.
    pub url: String,
    pub key: String,
}

impl RelayHost {
    /// `relay_base` like `http://localhost:8787` or `https://relay.example`.
    /// None when the base URL is unusable.
    pub fn start(relay_base: &str, host_name: impl Into<String>) -> Option<Self> {
        let base = relay_base.trim().trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return None;
        }
        let key = session_code();
        // Second token, never in the share URL — the relay binds it to the
        // room on first POST so link-holders can't overwrite broadcasts.
        let host_secret = session_key();
        let url = format!("{base}/{key}");
        let shared = Arc::new(Mutex::new(HostShared {
            np: None,
            host_name: host_name.into(),
            key: key.clone(),
            seq: 0,
            peers: HashMap::new(),
        }));
        let alive = Arc::new(AtomicBool::new(true));
        let peers = Arc::new(Mutex::new(0usize));
        let peer_names = Arc::new(Mutex::new(Vec::<String>::new()));
        let last_error = Arc::new(Mutex::new(None::<String>));
        let last_success = Arc::new(Mutex::new(None::<Instant>));
        let last_error_since = Arc::new(Mutex::new(None::<Instant>));
        {
            let s = Arc::clone(&shared);
            let a = Arc::clone(&alive);
            let p = Arc::clone(&peers);
            let pn = Arc::clone(&peer_names);
            let e = Arc::clone(&last_error);
            let ok_at = Arc::clone(&last_success);
            let err_since = Arc::clone(&last_error_since);
            let post = url.clone();
            std::thread::spawn(move || {
                let mut posted_seq = 0u64;
                let mut last_push = Instant::now() - Duration::from_secs(60);
                while a.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(700));
                    // Heartbeat: unchanged paused/idle hosts still keep the
                    // room warm, while playing hosts stay on the fast cadence
                    // for followers that cannot compensate cached relay age.
                    // Build no JSON at all on skipped ticks.
                    let Some((seq, body)) = ({
                        let s = s.lock().unwrap();
                        if should_skip_relay_push(
                            s.np.as_ref().map(|np| np.status),
                            s.seq,
                            posted_seq,
                            last_push.elapsed(),
                        ) {
                            None
                        } else {
                            let body = match &s.np {
                                Some(np) => serde_json::to_string(&Broadcast {
                                    host: s.host_name.clone(),
                                    listeners: pn.lock().unwrap().clone(),
                                    np: np.clone(),
                                    sent_at_ms: now_ms(),
                                    seq: s.seq,
                                    received_at: None,
                                })
                                .unwrap_or_else(|_| "null".into()),
                                None => "null".into(),
                            };
                            Some((s.seq, body))
                        }
                    }) else {
                        continue;
                    };
                    match ureq::post(&post)
                        .timeout(Duration::from_secs(4))
                        .set("Content-Type", "application/json")
                        .set("X-Host-Secret", &host_secret)
                        .send_string(&body)
                    {
                        Ok(resp) => {
                            posted_seq = seq;
                            last_push = Instant::now();
                            *e.lock().unwrap() = None;
                            *ok_at.lock().unwrap() = Some(Instant::now());
                            *err_since.lock().unwrap() = None;
                            if let Ok(Ok(v)) = resp
                                .into_string()
                                .map(|s| serde_json::from_str::<serde_json::Value>(&s))
                            {
                                if let Some(n) = v.get("peers").and_then(|n| n.as_u64()) {
                                    *p.lock().unwrap() = n as usize;
                                }
                                if let Some(names) = v.get("peerNames").and_then(|n| n.as_array()) {
                                    *pn.lock().unwrap() = names
                                        .iter()
                                        .filter_map(|n| n.as_str())
                                        .filter_map(clean_listener_name)
                                        .take(32)
                                        .collect();
                                }
                            }
                        }
                        Err(err) => {
                            *e.lock().unwrap() = Some(format!("relay unreachable: {err}"));
                            let mut since = err_since.lock().unwrap();
                            if since.is_none() {
                                *since = Some(Instant::now());
                            }
                        }
                    }
                }
            });
        }
        Some(Self {
            shared,
            alive,
            peers,
            peer_names,
            last_error,
            last_success,
            last_error_since,
            url,
            key,
        })
    }

    pub fn share_url(&self) -> Option<String> {
        Some(self.url.clone())
    }

    /// Same local-path stripping as `Host::publish`.
    pub fn publish(&self, np: &NowPlaying) {
        publish_shared(&self.shared, np);
    }

    /// Follower count reported by the relay on the last push.
    pub fn peers(&self) -> usize {
        *self.peers.lock().unwrap()
    }

    /// Names reported by the relay for recent followers.
    pub fn peer_names(&self) -> Vec<String> {
        self.peer_names.lock().unwrap().clone()
    }

    pub fn name(&self) -> String {
        self.shared.lock().unwrap().host_name.clone()
    }

    /// Why the last push failed — surfaced so a dead relay doesn't look
    /// like an active session in the UI.
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }

    /// Web-host health. A fresh failure can recover, but twenty seconds
    /// without a successful relay push means friends no longer see a live room.
    pub fn connection(&self) -> ListenConnection {
        let err_since = *self.last_error_since.lock().unwrap();
        let Some(err_since) = err_since else {
            return ListenConnection::Connected;
        };
        let ok_at = *self.last_success.lock().unwrap();
        if ok_at.is_some_and(|t| t.elapsed() < Duration::from_secs(20))
            || (ok_at.is_none() && err_since.elapsed() < Duration::from_secs(20))
        {
            ListenConnection::Reconnecting
        } else {
            ListenConnection::Lost
        }
    }
}

impl Drop for RelayHost {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// Split `addr` into (`ip:port`, optional session key from the URL path).
fn normalize_addr(addr: &str) -> (String, Option<String>) {
    let a = addr.trim().trim_end_matches('/');
    let a = a
        .strip_prefix("http://")
        .or_else(|| a.strip_prefix("https://"))
        .unwrap_or(a);
    let (host, key) = match a.split_once('/') {
        // `/state` from older URLs isn't a key; anything else is.
        Some((h, p)) => {
            let p = p.trim_matches('/');
            (h, (!p.is_empty() && p != "state").then(|| p.to_string()))
        }
        None => (a, None),
    };
    let host = if host.contains(':') {
        host.to_string()
    } else {
        format!("{host}:{LISTEN_PORT}")
    };
    (host, key)
}

/// `GET /<key>` against `ip:port` — minimal blocking client, bounded to
/// ~3s total so a hostile endpoint can't stall the caller.
fn fetch_broadcast(
    addr: &str,
    key: Option<&str>,
    listener_id: Option<&str>,
    listener_name: Option<&str>,
) -> Result<Option<Broadcast>, String> {
    let sock: std::net::SocketAddr = addr
        .parse()
        .map_err(|_| "bad address (expected ip:port)".to_string())?;
    let mut stream = TcpStream::connect_timeout(&sock, Duration::from_millis(1_500))
        .map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(1_500)))
        .ok();
    let identity_headers = format!(
        "{}{}",
        listener_id
            .and_then(clean_listener_id)
            .map(|id| format!("X-Listener-Id: {id}\r\n"))
            .unwrap_or_default(),
        listener_name
            .and_then(encode_listener_name)
            .map(|encoded| format!("X-Listener-Name: {encoded}\r\n"))
            .unwrap_or_default()
    );
    let req = format!(
        "GET /{} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{}\r\n",
        key.unwrap_or(""),
        identity_headers
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    loop {
        if started.elapsed() > Duration::from_secs(3) {
            return Err("response timed out".into());
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_BODY {
                    return Err("response too large".into());
                }
            }
            Err(_) => break,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    if head.starts_with("HTTP/1.1 403") || head.starts_with("HTTP/1.0 403") {
        return Err("bad session link".into());
    }
    let head_end = find(&buf, b"\r\n\r\n").ok_or("not an HTTP response")? + 4;
    let mut b: Option<Broadcast> =
        serde_json::from_slice(&buf[head_end..]).map_err(|_| "bad state payload".to_string())?;
    if let Some(b) = b.as_mut() {
        b.received_at = Some(Instant::now());
    }
    Ok(b)
}

/// What the follower should do to converge on the host's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    Nothing,
    /// Host plays a track the follower doesn't have loaded: the caller
    /// must locate it in the local library (by title/artist), then seek.
    FindTrack {
        title: String,
        artist: String,
        position_ms: u64,
        playing: bool,
    },
    /// Same track, position drifted: hard seek, then mirror whether the
    /// host is audible (a buffering pause must not leave the follower paused).
    Seek {
        position_ms: u64,
        playing: bool,
    },
    Pause,
    Resume,
}

/// Pure sync rule: compare the host broadcast with the local now-playing.
/// `drift_ms` is the tolerance before seeking.
pub fn sync_decision(host: &Broadcast, local: Option<&NowPlaying>, drift_ms: u64) -> SyncAction {
    let Some(ht) = &host.np.track else {
        // Host stopped entirely — pause if we were following along.
        return match local.map(|l| l.status) {
            Some(PlaybackStatus::Playing) => SyncAction::Pause,
            _ => SyncAction::Nothing,
        };
    };
    let host_pos = host.position_ms();
    // A buffering host is transport-playing but not audible; followers must
    // wait rather than run ahead and repeatedly rewind into the frozen position.
    let host_playing = host.np.status == PlaybackStatus::Playing && host.np.progressing;

    let same = local
        .and_then(|l| l.track.as_ref())
        .map(|lt| same_track(ht, lt))
        .unwrap_or(false);
    if !same {
        return SyncAction::FindTrack {
            title: ht.title.clone(),
            artist: ht.artist.clone(),
            position_ms: host_pos,
            playing: host_playing,
        };
    }
    let local = local.unwrap();
    if !host_playing {
        return match local.status {
            PlaybackStatus::Playing => SyncAction::Pause,
            // Host scrubbed a paused track: converge position too.
            _ if local.position_ms.abs_diff(host_pos) > drift_ms => SyncAction::Seek {
                position_ms: host_pos,
                playing: false,
            },
            _ => SyncAction::Nothing,
        };
    }
    let drift = local.position_ms.abs_diff(host_pos);
    if drift > drift_ms {
        return SyncAction::Seek {
            position_ms: host_pos,
            playing: true,
        };
    }
    match local.status {
        PlaybackStatus::Playing => SyncAction::Nothing,
        // Stopped (queue ended) restarts via the same Resume path — the
        // apply layer reloads the selected item.
        _ => SyncAction::Resume,
    }
}

/// Whether a host broadcast and a local snapshot refer to the same song.
/// Host ids are source-specific, so title+artist remains the cross-library
/// fallback used by sync decisions.
pub fn same_track(host: &Track, local: &Track) -> bool {
    local.id == host.id
        || (norm(&local.title) == norm(&host.title) && norm(&local.artist) == norm(&host.artist))
}

/// Speed the follower should use right now. Speed belongs to the mirrored
/// track, so a missing/unrelated local track keeps the user's own setting.
pub fn mirrored_playback_rate(host: &Broadcast, local: Option<&NowPlaying>) -> Option<f32> {
    let host_track = host.np.track.as_ref()?;
    let local_track = local?.track.as_ref()?;
    same_track(host_track, local_track).then(|| sanitize_playback_rate(host.np.playback_rate))
}

/// Case/space-insensitive compare for the fuzzy title+artist match.
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Track;

    fn np(title: &str, artist: &str, pos: u64, status: PlaybackStatus) -> NowPlaying {
        NowPlaying {
            track: Some(Track {
                id: format!("x:{artist}:{title}"),
                title: title.into(),
                artist: artist.into(),
                album: String::new(),
                artwork_url: String::new(),
                duration_ms: 200_000,
            }),
            status,
            position_ms: pos,
            playback_rate: 1.0,
            progressing: true,
            source_position_ms: None,
            source: "test".into(),
            updated_at_ms: 0,
        }
    }

    fn b(np: NowPlaying) -> Broadcast {
        Broadcast {
            host: "host".into(),
            listeners: Vec::new(),
            np,
            sent_at_ms: now_ms(),
            seq: 1,
            received_at: Some(Instant::now()),
        }
    }

    #[test]
    fn older_snapshots_default_to_normal_playback_rate() {
        let older: NowPlaying = serde_json::from_str(
            r#"{"track":null,"status":"playing","positionMs":1000,"source":"browser","updatedAtMs":0}"#,
        )
        .unwrap();
        assert_eq!(older.playback_rate, 1.0);
        assert!(older.progressing);
    }

    #[test]
    fn broadcast_position_scales_with_playback_rate() {
        let mut half = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        half.np.playback_rate = 0.5;
        half.received_at = Some(Instant::now() - Duration::from_secs(2));
        assert!((10_900..=11_100).contains(&half.position_ms()));

        let mut double = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        double.np.playback_rate = 2.0;
        double.received_at = Some(Instant::now() - Duration::from_secs(2));
        assert!((13_900..=14_100).contains(&double.position_ms()));
    }

    #[test]
    fn broadcast_position_sanitizes_invalid_playback_rate() {
        let mut invalid = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        invalid.np.playback_rate = f32::NAN;
        invalid.received_at = Some(Instant::now() - Duration::from_secs(2));
        assert!((11_900..=12_100).contains(&invalid.position_ms()));
    }

    #[test]
    fn broadcast_position_holds_while_source_is_not_progressing() {
        let mut buffering = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        buffering.np.progressing = false;
        buffering.received_at = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(buffering.position_ms(), 10_000);
    }

    #[test]
    fn snapshot_dirty_includes_rate_and_progression() {
        let base = np("A", "X", 10_000, PlaybackStatus::Playing);
        let mut rate = base.clone();
        rate.playback_rate = 0.5;
        assert!(snapshot_dirty(&base, &rate));
        let mut stalled = base.clone();
        stalled.progressing = false;
        assert!(snapshot_dirty(&base, &stalled));
    }

    #[test]
    fn mirrored_rate_only_applies_to_the_matching_track() {
        let mut host = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        host.np.playback_rate = 0.5;
        let local = np("A", "X", 10_000, PlaybackStatus::Playing);
        assert_eq!(mirrored_playback_rate(&host, Some(&local)), Some(0.5));

        let unrelated = np("Other", "X", 10_000, PlaybackStatus::Playing);
        assert_eq!(mirrored_playback_rate(&host, Some(&unrelated)), None);

        host.np.track = None;
        assert_eq!(mirrored_playback_rate(&host, Some(&local)), None);
    }

    #[test]
    fn relay_push_skip_protects_playing_position_freshness() {
        assert!(!should_skip_relay_push(
            Some(PlaybackStatus::Playing),
            7,
            7,
            Duration::from_millis(100)
        ));
        assert!(should_skip_relay_push(
            Some(PlaybackStatus::Paused),
            7,
            7,
            Duration::from_millis(100)
        ));
        assert!(should_skip_relay_push(
            None,
            7,
            7,
            Duration::from_millis(100)
        ));
        assert!(!should_skip_relay_push(
            Some(PlaybackStatus::Paused),
            8,
            7,
            Duration::from_millis(100)
        ));
        assert!(!should_skip_relay_push(
            Some(PlaybackStatus::Paused),
            7,
            7,
            Duration::from_secs(4)
        ));
    }

    #[test]
    fn snapshot_positions_mark_listener_visible_changes_dirty() {
        let old = np("A", "X", 10_000, PlaybackStatus::Playing);
        assert!(!snapshot_dirty(&old, &old.clone()));

        let mut moved = old.clone();
        moved.position_ms = 10_200;
        assert!(snapshot_dirty(&old, &moved));

        let paused = np("A", "X", 10_000, PlaybackStatus::Paused);
        assert!(!snapshot_dirty(&paused, &paused.clone()));
        let mut scrubbed = paused.clone();
        scrubbed.position_ms = 10_001;
        assert!(snapshot_dirty(&paused, &scrubbed));

        let mut next_track = old.clone();
        next_track.track.as_mut().unwrap().title = "B".into();
        assert!(snapshot_dirty(&old, &next_track));
    }

    #[test]
    fn publish_sequence_tracks_positions_and_idle_snapshots_stay_quiet() {
        let host = Host::start("test host", 0).unwrap();
        host.publish(&np("A", "X", 10_000, PlaybackStatus::Playing));
        assert_eq!(host.shared.lock().unwrap().seq, 1);

        host.publish(&np("A", "X", 10_010, PlaybackStatus::Playing));
        let s = host.shared.lock().unwrap();
        assert_eq!(s.seq, 2, "position updates are listener-visible");
        assert_eq!(s.np.as_ref().unwrap().position_ms, 10_010);
        drop(s);

        host.publish(&np("A", "X", 10_010, PlaybackStatus::Paused));
        assert_eq!(host.shared.lock().unwrap().seq, 3);
        host.publish(&np("A", "X", 10_010, PlaybackStatus::Paused));
        assert_eq!(
            host.shared.lock().unwrap().seq,
            3,
            "unchanged paused snapshots can use the slow heartbeat"
        );
        host.publish(&np("A", "X", 10_100, PlaybackStatus::Paused));
        assert_eq!(host.shared.lock().unwrap().seq, 4);
    }

    #[test]
    fn different_track_requests_find() {
        let d = sync_decision(
            &b(np("A", "X", 5_000, PlaybackStatus::Playing)),
            Some(&np("B", "Y", 5_000, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert!(matches!(d, SyncAction::FindTrack { .. }));
    }

    #[test]
    fn fuzzy_match_avoids_find() {
        let d = sync_decision(
            &b(np("A Song", "X", 5_000, PlaybackStatus::Playing)),
            Some(&np("a  song", "x", 5_100, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Nothing);
    }

    #[test]
    fn drift_seeks() {
        let d = sync_decision(
            &b(np("A", "X", 20_000, PlaybackStatus::Playing)),
            Some(&np("A", "X", 5_000, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert_eq!(
            d,
            SyncAction::Seek {
                position_ms: 20_000,
                playing: true
            }
        );
    }

    #[test]
    fn host_pause_pauses() {
        let d = sync_decision(
            &b(np("A", "X", 5_000, PlaybackStatus::Paused)),
            Some(&np("A", "X", 5_000, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Pause);
    }

    #[test]
    fn buffering_host_pauses_instead_of_rewinding_follower() {
        let mut host = b(np("A", "X", 5_000, PlaybackStatus::Playing));
        host.np.progressing = false;
        let d = sync_decision(
            &host,
            Some(&np("A", "X", 7_000, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Pause);
    }

    #[test]
    fn audible_host_seek_resumes_follower() {
        let mut host = b(np("A", "X", 10_000, PlaybackStatus::Playing));
        host.np.playback_rate = 2.0;
        let d = sync_decision(
            &host,
            Some(&np("A", "X", 7_000, PlaybackStatus::Paused)),
            DRIFT_MS,
        );
        assert_eq!(
            d,
            SyncAction::Seek {
                position_ms: 10_000,
                playing: true
            }
        );
    }

    #[test]
    fn paused_host_drift_seeks() {
        // Both paused at different positions: still converge.
        let d = sync_decision(
            &b(np("A", "X", 65_000, PlaybackStatus::Paused)),
            Some(&np("A", "X", 15_000, PlaybackStatus::Paused)),
            DRIFT_MS,
        );
        assert_eq!(
            d,
            SyncAction::Seek {
                position_ms: 65_000,
                playing: false
            }
        );
    }

    #[test]
    fn stopped_follower_resumes() {
        let d = sync_decision(
            &b(np("A", "X", 1_000, PlaybackStatus::Playing)),
            Some(&np("A", "X", 1_000, PlaybackStatus::Stopped)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Resume);
    }

    #[test]
    fn host_play_resumes() {
        let d = sync_decision(
            &b(np("A", "X", 5_000, PlaybackStatus::Playing)),
            Some(&np("A", "X", 5_000, PlaybackStatus::Paused)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Resume);
    }

    #[test]
    fn host_stopped_pauses_local() {
        let mut host = np("A", "X", 0, PlaybackStatus::Stopped);
        host.track = None;
        let d = sync_decision(
            &b(host),
            Some(&np("A", "X", 5_000, PlaybackStatus::Playing)),
            DRIFT_MS,
        );
        assert_eq!(d, SyncAction::Pause);
    }

    #[test]
    fn addr_normalization() {
        assert_eq!(
            normalize_addr("192.168.1.5"),
            ("192.168.1.5:17894".to_string(), None)
        );
        assert_eq!(
            normalize_addr("http://192.168.1.5:9999"),
            ("192.168.1.5:9999".to_string(), None)
        );
        assert_eq!(
            normalize_addr("10.0.0.2:17894/"),
            ("10.0.0.2:17894".to_string(), None)
        );
        assert_eq!(
            normalize_addr("10.0.0.2:1/state"),
            ("10.0.0.2:1".to_string(), None)
        );
        assert_eq!(
            normalize_addr("http://10.0.0.2:17894/abcdef0123456789"),
            (
                "10.0.0.2:17894".to_string(),
                Some("abcdef0123456789".to_string())
            )
        );
    }

    #[test]
    fn typed_session_codes_join_the_default_relay() {
        assert_eq!(
            normalize_session_code("k7m4-q2xa"),
            Some("K7M4Q2XA".to_string())
        );
        assert_eq!(
            normalize_session_code(" K7M4 Q2XA "),
            Some("K7M4Q2XA".to_string())
        );
        assert!(normalize_session_code("K7M4Q2X").is_none());
        assert!(normalize_session_code("K7M4Q2XI").is_none());
        assert!(normalize_session_code("K7M4Q2X0").is_none());
        match Endpoint::parse("k7m4-q2xa") {
            Endpoint::Url(url) => assert_eq!(url, format!("{DEFAULT_RELAY}/K7M4Q2XA")),
            Endpoint::Tcp { .. } => panic!("session code must join through the relay"),
        }
    }

    #[test]
    fn web_sessions_use_short_unambiguous_codes() {
        let host = RelayHost::start("http://127.0.0.1:9", "wan host").unwrap();
        assert_eq!(host.key.len(), SESSION_CODE_LEN);
        assert_eq!(
            normalize_session_code(&host.key).as_deref(),
            Some(host.key.as_str())
        );
        assert!(host.url.ends_with(&host.key));
    }

    #[test]
    fn host_serves_state() {
        let host = Host::start("test host", 19_994).unwrap();
        host.publish(&np("Song", "Artist", 1_234, PlaybackStatus::Playing));
        // Wrong/no key → 403.
        assert!(fetch_broadcast("127.0.0.1:19994", None, None, None).is_err());
        let got = fetch_broadcast("127.0.0.1:19994", Some(&host.key), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(got.host, "test host");
        assert_eq!(got.np.track.unwrap().title, "Song");
    }

    fn raw_get(port: u16, key: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        write!(
            stream,
            "GET /{key} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    }

    #[test]
    fn lan_host_preferred_port_falls_back_to_ephemeral() {
        let blocker = TcpListener::bind(("0.0.0.0", LISTEN_PORT)).unwrap();
        let host = Host::start_preferred("test host").unwrap();
        assert_ne!(host.port, LISTEN_PORT);
        assert!(
            raw_get(host.port, &host.key).starts_with("HTTP/1.1 200 OK"),
            "fallback listener must serve state"
        );
        drop(blocker);
    }

    #[test]
    fn lan_host_reads_fragmented_request_headers() {
        let host = Host::start("test host", 0).unwrap();
        assert!(host.port != 0);
        if let Some(url) = host.share_url() {
            assert!(url.contains(&format!(":{}", host.port)), "{url}");
        }
        host.publish(&np("Song", "Artist", 1_234, PlaybackStatus::Playing));
        let req = format!(
            "GET /{} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            host.key
        );
        let mut stream = TcpStream::connect(("127.0.0.1", host.port)).unwrap();
        let split = req.len() / 2;
        stream.write_all(&req.as_bytes()[..split]).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        stream.write_all(&req.as_bytes()[split..]).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
    }

    #[test]
    fn lan_host_admission_caps_globally_and_per_ip() {
        let active = AtomicUsize::new(0);
        let by_ip = Mutex::new(HashMap::new());
        for _ in 0..MAX_CONNECTIONS_PER_IP {
            assert!(admit_connection(&active, &by_ip, "10.0.0.1"));
        }
        assert!(
            !admit_connection(&active, &by_ip, "10.0.0.1"),
            "one peer must not monopolize the host"
        );
        for i in 0..(MAX_CONNECTIONS - MAX_CONNECTIONS_PER_IP) {
            assert!(admit_connection(&active, &by_ip, &format!("10.0.1.{i}")));
        }
        assert!(
            !admit_connection(&active, &by_ip, "10.0.2.1"),
            "global cap must remain as a resource-exhaustion backstop"
        );
        release_connection(&active, &by_ip, "10.0.0.1");
        assert!(admit_connection(&active, &by_ip, "10.0.2.1"));
    }

    #[test]
    fn lan_host_per_ip_connection_cap_rejects_overflow_and_recovers() {
        let host = Host::start("test host", 0).unwrap();
        let mut idle = Vec::new();
        for _ in 0..MAX_CONNECTIONS_PER_IP {
            idle.push(TcpStream::connect(("127.0.0.1", host.port)).unwrap());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while host.active_connections() < MAX_CONNECTIONS_PER_IP {
            assert!(
                Instant::now() < deadline,
                "host did not accept idle connections"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // The cap is enforced before HTTP parsing. Do not send a request in
        // this probe: unread bytes can race the server's close and produce a
        // TCP reset even though the connection was rejected correctly.
        let mut denied_stream = TcpStream::connect(("127.0.0.1", host.port)).unwrap();
        denied_stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut denied = String::new();
        let _ = denied_stream.read_to_string(&mut denied);
        assert!(
            denied.starts_with("HTTP/1.1 429 Too Many Requests"),
            "overflow connection must be rejected"
        );

        drop(idle.pop());
        let deadline = Instant::now() + Duration::from_secs(2);
        while host.active_connections() >= MAX_CONNECTIONS_PER_IP {
            assert!(
                Instant::now() < deadline,
                "closed connection did not free its slot"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            raw_get(host.port, &host.key).starts_with("HTTP/1.1 200 OK"),
            "host must recover once a slot frees"
        );
    }

    #[test]
    fn lan_host_slow_header_drip_uses_absolute_deadline() {
        let host = Host::start("test host", 0).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", host.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        stream.write_all(b"GET /slow").unwrap();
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
    fn listener_names_roundtrip_unicode_and_reject_bad_headers() {
        let encoded = encode_listener_name(" Ana ♥ 音").unwrap();
        assert_eq!(decode_listener_name(&encoded).as_deref(), Some("Ana ♥ 音"));
        assert!(decode_listener_name("not-hex").is_none());
        assert!(decode_listener_name("abc").is_none());
        assert!(decode_listener_name(&"ab".repeat(97)).is_none());
        assert!(encode_listener_name("   ").is_none());
        assert_eq!(clean_listener_name(&"a".repeat(40)).unwrap().len(), 32);
    }

    #[test]
    fn lan_host_shares_named_listeners() {
        let host = Host::start("test host", 19_996).unwrap();
        host.publish(&np("Song", "Artist", 1_234, PlaybackStatus::Playing));
        let got = fetch_broadcast(
            "127.0.0.1:19996",
            Some(&host.key),
            Some("0123456789abcdef"),
            Some("Ana ♥"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(got.listeners, vec!["Ana ♥".to_string()]);
        assert_eq!(host.peer_names(), vec!["Ana ♥".to_string()]);

        let got = fetch_broadcast(
            "127.0.0.1:19996",
            Some(&host.key),
            Some("fedcba9876543210"),
            Some("Lucas"),
        )
        .unwrap()
        .unwrap();
        assert!(got.listeners.contains(&"Ana ♥".to_string()));
        assert!(got.listeners.contains(&"Lucas".to_string()));
        assert_eq!(host.peers(), 2);
    }

    #[test]
    fn publish_strips_local_paths() {
        let host = Host::start("p", 19_995).unwrap();
        let mut n = np("Song", "Artist", 0, PlaybackStatus::Playing);
        n.track.as_mut().unwrap().id = "/home/fausto/Music/song.mp3".into();
        n.track.as_mut().unwrap().artwork_url = "/home/fausto/.cache/art.jpg".into();
        host.publish(&n);
        let got = fetch_broadcast("127.0.0.1:19995", Some(&host.key), None, None)
            .unwrap()
            .unwrap();
        let raw = serde_json::to_string(&got).unwrap();
        assert!(!raw.contains("/home/fausto"));
        assert!(!got.np.track.as_ref().unwrap().id.contains('/'));
    }

    #[test]
    fn relay_roundtrip() {
        // In-process WAN path: relay room + RelayHost push + Follower join.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = crate::relay::Relay::on(listener).unwrap();
        let base = format!("http://{}", relay.addr);

        let host = RelayHost::start(&base, "wan host").unwrap();
        host.publish(&np(
            "Relay Song",
            "Relay Artist",
            9_000,
            PlaybackStatus::Playing,
        ));
        // The room exists only after the host's first push lands.
        let mut follower = None;
        for _ in 0..20 {
            match Follower::join_with_name(&host.url, Some("Relay Ana ♥")) {
                Ok(f) => {
                    follower = Some(f);
                    break;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(150)),
            }
        }
        let follower = follower.expect("follower should join the relay room");
        let b = follower.latest().expect("broadcast should arrive");
        assert_eq!(b.host, "wan host");
        assert_eq!(b.np.track.unwrap().title, "Relay Song");

        // The app publishes every playback tick; do the same while the relay
        // reports the follower's name back to the host and the next broadcast
        // carries the room roster to followers.
        for _ in 0..60 {
            host.publish(&np(
                "Relay Song",
                "Relay Artist",
                9_100,
                PlaybackStatus::Playing,
            ));
            if host.peer_names().contains(&"Relay Ana ♥".to_string())
                && follower.peer_names().contains(&"Relay Ana ♥".to_string())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(host.peer_names().contains(&"Relay Ana ♥".to_string()));
        assert!(follower.peer_names().contains(&"Relay Ana ♥".to_string()));
        assert_eq!(host.peers(), 1);
    }

    #[test]
    fn relay_host_rejects_bad_base() {
        assert!(RelayHost::start("not-a-url", "x").is_none());
        assert!(RelayHost::start("", "x").is_none());
    }

    fn response_server(response: impl Into<String>) -> String {
        let response = response.into();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let response = response.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(response.as_bytes());
                });
            }
        });
        addr
    }

    #[test]
    fn stale_relay_room_is_offline_not_connected() {
        let addr = response_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Room-Age-Ms: 9000\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnull",
        );
        let url = format!("http://{addr}/K7M4Q2XA");
        let outcome = fetch_broadcast_url(&url, None, None).unwrap();
        assert!(!outcome.live);
        assert!(outcome.broadcast.is_none());

        let err = match Follower::join(&url) {
            Err(err) => err,
            Ok(_) => panic!("stale relay room must not be joinable"),
        };
        assert!(err.contains("host is offline"), "{err}");
    }

    #[test]
    fn relay_room_age_backdates_playback_extrapolation() {
        let body =
            serde_json::to_string(&b(np("A", "X", 10_000, PlaybackStatus::Playing))).unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Room-Age-Ms: 2000\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let addr = response_server(response);
        let outcome = fetch_broadcast_url(&format!("http://{addr}/K7M4Q2XA"), None, None).unwrap();
        let broadcast = outcome.broadcast.unwrap();
        assert!(outcome.live);
        assert!(
            broadcast.position_ms() >= 11_500,
            "position {} did not include most of the 2s relay room age",
            broadcast.position_ms()
        );
        assert!(broadcast.position_ms() < 14_000);
    }

    #[test]
    fn fresh_empty_relay_room_still_counts_as_live() {
        let addr = response_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Room-Age-Ms: 1000\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnull",
        );
        let outcome = fetch_broadcast_url(&format!("http://{addr}/K7M4Q2XA"), None, None).unwrap();
        assert!(outcome.live);
        assert!(outcome.broadcast.is_none());
    }

    #[test]
    fn failed_join_probe_does_not_share_listener_name() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let heads = Arc::new(Mutex::new(Vec::<String>::new()));
        let h = Arc::clone(&heads);
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                h.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Room-Age-Ms: 9000\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnull",
                );
            }
        });

        let err = match Follower::join_with_name(
            &format!("http://{addr}/K7M4Q2XA"),
            Some("Private Name"),
        ) {
            Err(err) => err,
            Ok(_) => panic!("stale room must not be joinable"),
        };
        assert!(err.contains("host is offline"), "{err}");
        let head = heads.lock().unwrap().join("\n").to_lowercase();
        assert!(!head.contains("x-listener-name"), "{head}");
    }

    #[test]
    fn follower_connection_degrades_connected_reconnecting_lost() {
        let follower_at = |age_secs: u64| Follower {
            shared: Arc::new(Mutex::new(FollowShared {
                latest: None,
                host_name: None,
                last_live: Some(Instant::now() - Duration::from_secs(age_secs)),
                last_error: None,
                peer_names: vec!["Ana".to_string()],
            })),
            alive: Arc::new(AtomicBool::new(false)),
            addr: "test".into(),
        };
        assert_eq!(follower_at(1).connection(), ListenConnection::Connected);
        assert_eq!(follower_at(1).peer_names(), vec!["Ana".to_string()]);
        assert_eq!(follower_at(5).connection(), ListenConnection::Reconnecting);
        assert_eq!(follower_at(5).peer_names(), vec!["Ana".to_string()]);
        assert_eq!(follower_at(21).connection(), ListenConnection::Lost);
        assert!(follower_at(21).peer_names().is_empty());
    }
}
