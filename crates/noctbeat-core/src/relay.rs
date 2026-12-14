//! WAN relay for Listen Along: a dumb room store. The host POSTs its
//! latest Broadcast to `/<key>`; followers GET the same path. No accounts,
//! no persistence — rooms expire when the host stops pushing.
//!
//! Deployed behind a TLS-terminating edge this turns the LAN-only
//! host/follower pair into one that works across the internet: the share
//! URL is `https://<relay>/<key>` and `Follower::join` fetches it directly.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Rooms idle longer than this are dropped — the host pushes ~1Hz, so a
/// minute and a half of silence means the session ended.
const ROOM_TTL: Duration = Duration::from_secs(90);
/// Broadcasts are small metadata JSON. Keeping the body cap tight bounds
/// memory abuse of the unauthenticated public relay (1024 rooms × 32 KiB).
const MAX_BODY: usize = 32 * 1024;
/// Listen metadata needs only a handful of small ASCII headers. Cap incomplete
/// header blocks independently so slow/header-only attackers cannot grow the
/// per-connection buffer while offering no usable request.
const MAX_HEAD: usize = 8 * 1024;
/// Hard cap on live rooms — the relay is unauthenticated, so without a
/// bound an uploader could allocate memory until the process dies.
const MAX_ROOMS: usize = 1024;
/// A follower that fetched within this window counts as listening.
const PEER_FRESH: Duration = Duration::from_secs(15);
/// Cap on tracked listeners per room — listener IDs are client-supplied, so
/// unbounded keys would let one client inflate the count and grow the map
/// forever.
const MAX_PEERS: usize = 256;
/// Fixed-window application rate limits for the unauthenticated public
/// relay. Forwarded client IPs are trusted only behind a configured edge;
/// direct connections use their socket peer so callers cannot rotate
/// X-Forwarded-For values to evade quota.
const RATE_WINDOW: Duration = Duration::from_secs(10);
/// Legit playing hosts POST about 1.4 times/sec; 20 per window leaves room
/// for startup bursts while bounding upload bandwidth abuse.
const MAX_POSTS_PER_WINDOW: usize = 20;
/// Each follower GETs about 1.25 times/sec. 50 allows several friends behind
/// one NAT while making room-code scanning impractical.
const MAX_GETS_PER_WINDOW: usize = 50;
const MAX_OTHER_REQUESTS_PER_WINDOW: usize = 20;
/// Buckets expire after one window, but cap the map as well so a distributed
/// client cannot grow memory without bound.
const MAX_RATE_KEYS: usize = 4096;
/// The relay serves one connection per blocking thread. Cap live connections
/// so slow/headerless clients cannot exhaust memory or thread creation before
/// request rate limiting even gets a complete header block to classify.
const MAX_CONNECTIONS: usize = 128;
/// Idle timeouts alone do not stop slow drips (one byte before every timeout
/// resets progress). Bound total header/body time so each connection thread
/// has a finite lifetime even when the client keeps trickling bytes.
const HEADER_TIMEOUT: Duration = Duration::from_secs(2);
const BODY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug)]
struct RateBucket {
    started_at: Instant,
    count: usize,
}

#[derive(Debug, Default)]
struct RateLimiter {
    buckets: HashMap<(&'static str, String), RateBucket>,
}

impl RateLimiter {
    fn allow(&mut self, kind: &'static str, client: &str, max: usize, now: Instant) -> bool {
        self.buckets
            .retain(|_, b| now.saturating_duration_since(b.started_at) < RATE_WINDOW);
        let key = (kind, client.to_string());
        if !self.buckets.contains_key(&key) && self.buckets.len() >= MAX_RATE_KEYS {
            return false;
        }
        let bucket = self.buckets.entry(key).or_insert(RateBucket {
            started_at: now,
            count: 0,
        });
        if bucket.count >= max {
            return false;
        }
        bucket.count += 1;
        true
    }
}

struct Room {
    body: Vec<u8>,
    touched: Instant,
    /// Secret the first POST bound to this room; later POSTs must repeat
    /// it via `X-Host-Secret` — followers only know the room key.
    host_secret: Option<String>,
    /// Follower IPs that fetched recently — reported back to the host.
    peers: HashMap<String, PeerSeen>,
}

struct PeerSeen {
    name: Option<String>,
    seen: Instant,
}

struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

#[derive(Clone, Copy)]
enum ForwardedTrust {
    Direct,
    Cloudflare,
    XForwardedFor,
}

/// Forwarded headers are safe only when every connection passes through an
/// edge that overwrites them. Render fronts web services with Cloudflare and
/// sets `RENDER=true`; other reverse proxies opt into X-Forwarded-For trust
/// explicitly. These modes stay separate because a generic XFF proxy cannot
/// be expected to sanitize Cloudflare-specific headers.
fn forwarded_trust() -> ForwardedTrust {
    if env_flag("RENDER") {
        ForwardedTrust::Cloudflare
    } else if env_flag("NOCTBEAT_RELAY_TRUST_PROXY") {
        ForwardedTrust::XForwardedFor
    } else {
        ForwardedTrust::Direct
    }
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

pub struct Relay {
    rooms: Arc<Mutex<HashMap<String, Room>>>,
    alive: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    /// Bound address as `ip:port` — port 0 binds report the real port.
    pub addr: String,
}

impl Relay {
    /// Listen on `0.0.0.0:port`. None if the bind fails.
    pub fn start(port: u16) -> Option<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port)).ok()?;
        Self::on(listener)
    }

    /// Serve on an already-bound listener (tests use port 0).
    pub fn on(listener: TcpListener) -> Option<Self> {
        Self::on_with_forwarded_trust(listener, forwarded_trust())
    }

    fn on_with_forwarded_trust(
        listener: TcpListener,
        forwarded_trust: ForwardedTrust,
    ) -> Option<Self> {
        listener.set_nonblocking(true).ok()?;
        let addr = listener.local_addr().ok()?.to_string();
        let rooms: Arc<Mutex<HashMap<String, Room>>> = Arc::new(Mutex::new(HashMap::new()));
        let rate_limiter = Arc::new(Mutex::new(RateLimiter::default()));
        let alive = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&rooms);
        let rl = Arc::clone(&rate_limiter);
        let a = Arc::clone(&alive);
        let act = Arc::clone(&active);
        std::thread::spawn(move || {
            while a.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        // Accepted sockets inherit nonblocking mode on some
                        // platforms. Worker reads depend on blocking reads plus
                        // absolute deadlines, so normalize the mode explicitly.
                        if stream.set_nonblocking(false).is_err() {
                            continue;
                        }
                        if act.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                            let mut stream = stream;
                            let _ = reply(&mut stream, 429, b"{}");
                            continue;
                        }
                        act.fetch_add(1, Ordering::Relaxed);
                        let r2 = Arc::clone(&r);
                        let rl2 = Arc::clone(&rl);
                        let act2 = Arc::clone(&act);
                        let spawned = std::thread::Builder::new().spawn(move || {
                            let _guard = ConnectionGuard(act2);
                            serve(stream, peer.ip().to_string(), &r2, &rl2, forwarded_trust)
                        });
                        if spawned.is_err() {
                            act.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        });
        Some(Self {
            rooms,
            alive,
            active,
            addr,
        })
    }

    /// Live room count (diagnostics/tests).
    pub fn rooms(&self) -> usize {
        self.rooms.lock().unwrap().len()
    }

    /// Live connection count (diagnostics/tests).
    pub fn active_connections(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

fn read_chunk(stream: &mut TcpStream, chunk: &mut [u8], deadline: Instant) -> Option<usize> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(now)));
        match stream.read(chunk) {
            Ok(0) => return None,
            Ok(n) => return Some(n),
            // A read timeout can fire marginally before `Instant` observes the
            // deadline; loop once more so the absolute deadline is authoritative.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return None,
        }
    }
}

fn serve(
    mut stream: TcpStream,
    ip: String,
    rooms: &Arc<Mutex<HashMap<String, Room>>>,
    rate_limiter: &Arc<Mutex<RateLimiter>>,
    forwarded_trust: ForwardedTrust,
) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::with_capacity(16 * 1024);
    let mut chunk = [0u8; 8192];
    // Read only until the head is complete. Rate limiting happens before the
    // body is consumed so quota-dodging large uploads cannot bypass it.
    let head_deadline = Instant::now() + HEADER_TIMEOUT;
    let head_end = loop {
        let Some(n) = read_chunk(&mut stream, &mut chunk, head_deadline) else {
            return;
        };
        buf.extend_from_slice(&chunk[..n]);
        // Body bytes can share the read that completes the headers;
        // the cap applies only while the header block is incomplete.
        if let Some(end) = find(&buf, b"\r\n\r\n") {
            break end;
        }
        if buf.len() > MAX_HEAD {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut parts = head.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").trim_matches('/');
    let content_len = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
        })
        .unwrap_or(0);
    let header_values = |name: &str| -> Vec<String> {
        head.lines()
            .filter_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix(&format!("{name}:"))
                    .map(|v| v.trim().to_string())
            })
            .collect()
    };
    let header = |name: &str| header_values(name).into_iter().next();
    let valid_ip = |v: String| {
        v.split(',')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<IpAddr>().ok().map(|_| s.to_string()))
    };
    let single_ip_header = |name: &str| {
        match header_values(name).as_slice() {
            // These Cloudflare headers carry one IP, not a proxy chain. Reject
            // duplicates/comma-separated values rather than guessing which one
            // the edge wrote.
            [v] => v.parse::<IpAddr>().ok().map(|_| v.clone()),
            _ => None,
        }
    };
    let forwarded_ip = match forwarded_trust {
        // Cloudflare overwrites these with the real client address. Do not
        // fall back to XFF here: clients can supply their own XFF chain.
        ForwardedTrust::Cloudflare => {
            single_ip_header("cf-connecting-ip").or_else(|| single_ip_header("true-client-ip"))
        }
        ForwardedTrust::XForwardedFor => header("x-forwarded-for").and_then(valid_ip),
        ForwardedTrust::Direct => None,
    };
    let client_ip = forwarded_ip.unwrap_or_else(|| ip.clone());
    let (rate_kind, rate_max) = match method {
        "PUT" | "POST" => ("post", MAX_POSTS_PER_WINDOW),
        "GET" => ("get", MAX_GETS_PER_WINDOW),
        _ => ("other", MAX_OTHER_REQUESTS_PER_WINDOW),
    };
    if !rate_limiter
        .lock()
        .unwrap()
        .allow(rate_kind, &client_ip, rate_max, Instant::now())
    {
        let _ = reply(&mut stream, 429, b"{}");
        return;
    }
    // Reject oversized declarations explicitly instead of closing
    // mid-request; otherwise the edge reports a confusing 502 for a
    // predictable client error.
    if content_len > MAX_BODY {
        let _ = reply(&mut stream, 400, b"{}");
        return;
    }
    let body_start = head_end + 4;
    let body_end = body_start + content_len;
    let body_deadline = Instant::now() + BODY_TIMEOUT;
    while buf.len() < body_end {
        let Some(n) = read_chunk(&mut stream, &mut chunk, body_deadline) else {
            return;
        };
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[body_start..body_end].to_vec();
    // Listener IDs distinguish friends sharing one NAT/IP. Without one
    // (older clients), fall back to the forwarded/IP identity used before.
    let peer_key = header("x-listener-id")
        .as_deref()
        .and_then(crate::listen::clean_listener_id)
        .unwrap_or(client_ip);
    let host_secret = header("x-host-secret");
    let listener_name = header("x-listener-name")
        .as_deref()
        .and_then(crate::listen::decode_listener_name);

    let mut g = rooms.lock().unwrap();
    g.retain(|_, r| r.touched.elapsed() < ROOM_TTL);
    match method {
        "PUT" | "POST" => {
            if body.is_empty() || body.len() > MAX_BODY {
                let _ = reply(&mut stream, 400, b"{}");
                return;
            }
            if let Some(existing) = g.get(path) {
                // A room with a bound secret only accepts uploads that
                // repeat it — anyone holding the share link could else
                // forge broadcasts for the room's followers.
                if let Some(sec) = &existing.host_secret {
                    if host_secret.as_deref() != Some(sec.as_str()) {
                        let _ = reply(&mut stream, 403, b"{}");
                        return;
                    }
                }
            } else if g.len() >= MAX_ROOMS {
                let _ = reply(&mut stream, 429, b"{}");
                return;
            }
            let room = g.entry(path.to_string()).or_insert_with(|| Room {
                body: Vec::new(),
                touched: Instant::now(),
                host_secret: host_secret.clone(),
                peers: HashMap::new(),
            });
            room.body = body;
            room.touched = Instant::now();
            room.peers.retain(|_, p| p.seen.elapsed() < PEER_FRESH);
            let out = serde_json::json!({
                "peers": room.peers.len(),
                "peerNames": fresh_peer_names(&room.peers),
            })
            .to_string();
            let _ = reply(&mut stream, 200, out.as_bytes());
        }
        "GET" => {
            let Some(room) = g.get_mut(path) else {
                let _ = reply(&mut stream, 404, b"null");
                return;
            };
            room.peers.retain(|_, p| p.seen.elapsed() < PEER_FRESH);
            if room.peers.len() < MAX_PEERS || room.peers.contains_key(&peer_key) {
                room.peers.insert(
                    peer_key,
                    PeerSeen {
                        name: listener_name.clone(),
                        seen: Instant::now(),
                    },
                );
            }
            let body = room.body.clone();
            // Followers use the age to drop sessions whose host went
            // silent — otherwise the cached body looks freshly fetched
            // until the TTL expires and playback keeps rewinding.
            let age_ms = room.touched.elapsed().as_millis() as u64;
            drop(g);
            let _ = reply_with_headers(
                &mut stream,
                200,
                &body,
                &[format!("X-Room-Age-Ms: {age_ms}")],
            );
        }
        _ => {
            let _ = reply(&mut stream, 405, b"{}");
        }
    }
}

fn reply(stream: &mut TcpStream, code: u16, body: &[u8]) -> std::io::Result<()> {
    reply_with_headers(stream, code, body, &[])
}

fn reply_with_headers(
    stream: &mut TcpStream,
    code: u16,
    body: &[u8],
    extra: &[String],
) -> std::io::Result<()> {
    let status = match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        429 => "429 Too Many Requests",
        _ => "500",
    };
    stream.write_all(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
            body.len(),
            extra.join("\r\n") + if extra.is_empty() { "" } else { "\r\n" },
        )
        .as_bytes(),
    )?;
    stream.write_all(body)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn request(addr: &str, text: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    fn post_request(room: &str, secret: &str, client: &str) -> String {
        format!(
            "POST /{room} HTTP/1.1\r\nHost: relay\r\nContent-Length: 2\r\nConnection: close\r\nX-Host-Secret: {secret}\r\nX-Forwarded-For: {client}\r\n\r\n{{}}"
        )
    }

    fn post_request_with_cf(room: &str, secret: &str, client: &str, cf: &str) -> String {
        format!(
            "POST /{room} HTTP/1.1\r\nHost: relay\r\nContent-Length: 2\r\nConnection: close\r\nX-Host-Secret: {secret}\r\nCF-Connecting-IP: {cf}\r\nX-Forwarded-For: {client}\r\n\r\n{{}}"
        )
    }

    fn assert_post_quota(addr: &str, make_request: impl Fn(usize) -> String) {
        for i in 0..=MAX_POSTS_PER_WINDOW {
            let out = request(addr, &make_request(i));
            if i < MAX_POSTS_PER_WINDOW {
                assert!(out.starts_with("HTTP/1.1 200 OK"), "{i}: {out}");
            } else {
                assert!(
                    out.starts_with("HTTP/1.1 429 Too Many Requests"),
                    "{i}: {out}"
                );
            }
        }
    }

    fn wait_for_connections(relay: &Relay, expected: usize) {
        for _ in 0..200 {
            if relay.active_connections() == expected {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "connections did not reach {expected}; got {}",
            relay.active_connections()
        );
    }

    #[test]
    fn rate_limiter_windows_are_per_client_and_expire() {
        let mut limiter = RateLimiter::default();
        let now = Instant::now();
        for _ in 0..3 {
            assert!(limiter.allow("post", "198.51.100.1", 3, now));
        }
        assert!(!limiter.allow("post", "198.51.100.1", 3, now));
        assert!(limiter.allow("post", "198.51.100.2", 3, now));
        assert!(limiter.allow("get", "198.51.100.1", 3, now));
        assert!(limiter.allow("post", "198.51.100.1", 3, now + RATE_WINDOW));
    }

    #[test]
    fn posts_are_rate_limited_per_forwarded_client() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay =
            Relay::on_with_forwarded_trust(listener, ForwardedTrust::XForwardedFor).unwrap();
        for _ in 0..MAX_POSTS_PER_WINDOW {
            let out = request(
                &relay.addr,
                &post_request("rate-room", "secret", "203.0.113.10"),
            );
            assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
        }
        let out = request(
            &relay.addr,
            &post_request("rate-room", "secret", "203.0.113.10"),
        );
        assert!(out.starts_with("HTTP/1.1 429 Too Many Requests"), "{out}");

        let other = request(
            &relay.addr,
            &post_request("rate-room", "secret", "203.0.113.11"),
        );
        assert!(other.starts_with("HTTP/1.1 200 OK"), "{other}");
    }

    #[test]
    fn cloudflare_ip_takes_precedence_over_spoofed_forwarded_for() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on_with_forwarded_trust(listener, ForwardedTrust::Cloudflare).unwrap();
        assert_post_quota(&relay.addr, |i| {
            post_request_with_cf(
                "cf-room",
                "secret",
                &format!("203.0.113.{i}"),
                "198.51.100.99",
            )
        });
    }

    #[test]
    fn duplicate_cloudflare_ip_headers_are_not_trusted() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on_with_forwarded_trust(listener, ForwardedTrust::Cloudflare).unwrap();
        assert_post_quota(&relay.addr, |i| {
            let cf = format!("198.51.100.{i}");
            format!(
                "POST /duplicate-cf-room HTTP/1.1\r\nHost: relay\r\nContent-Length: 2\r\nConnection: close\r\nX-Host-Secret: secret\r\nCF-Connecting-IP: {cf}\r\nCF-Connecting-IP: {cf}\r\n\r\n{{}}"
            )
        });
    }

    #[test]
    fn cloudflare_mode_never_falls_back_to_spoofed_forwarded_for() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on_with_forwarded_trust(listener, ForwardedTrust::Cloudflare).unwrap();
        assert_post_quota(&relay.addr, |i| {
            post_request("cf-fallback-room", "secret", &format!("203.0.113.{i}"))
        });
    }

    #[test]
    fn gets_are_rate_limited_even_when_scanning_missing_rooms() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay =
            Relay::on_with_forwarded_trust(listener, ForwardedTrust::XForwardedFor).unwrap();
        for i in 0..MAX_GETS_PER_WINDOW {
            let out = request(
                &relay.addr,
                &format!(
                    "GET /missing{i} HTTP/1.1\r\nHost: relay\r\nConnection: close\r\nX-Forwarded-For: 203.0.113.20\r\n\r\n"
                ),
            );
            assert!(out.starts_with("HTTP/1.1 404 Not Found"), "{out}");
        }
        let out = request(
            &relay.addr,
            "GET /missing-final HTTP/1.1\r\nHost: relay\r\nConnection: close\r\nX-Forwarded-For: 203.0.113.20\r\n\r\n",
        );
        assert!(out.starts_with("HTTP/1.1 429 Too Many Requests"), "{out}");
    }

    #[test]
    fn forwarded_for_is_ignored_without_a_trusted_edge() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on_with_forwarded_trust(listener, ForwardedTrust::Direct).unwrap();
        assert_post_quota(&relay.addr, |i| {
            post_request("spoofed-room", "secret", &format!("203.0.113.{i}"))
        });
    }

    #[test]
    fn connection_cap_rejects_overflow_and_recovers() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on(listener).unwrap();
        let mut idle = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            idle.push(TcpStream::connect(&relay.addr).unwrap());
        }
        wait_for_connections(&relay, MAX_CONNECTIONS);

        let mut denied_stream = TcpStream::connect(&relay.addr).unwrap();
        let _ = denied_stream
            .write_all(post_request("overflow-room", "secret", "203.0.113.50").as_bytes());
        let mut denied = String::new();
        let _ = denied_stream.read_to_string(&mut denied);
        assert!(
            denied.starts_with("HTTP/1.1 429 Too Many Requests"),
            "over-cap request was not rejected explicitly: {denied}"
        );

        drop(idle.pop());
        wait_for_connections(&relay, MAX_CONNECTIONS - 1);
        let allowed = request(
            &relay.addr,
            &post_request("overflow-room", "secret", "203.0.113.50"),
        );
        assert!(allowed.starts_with("HTTP/1.1 200 OK"), "{allowed}");
        drop(idle);
    }

    #[test]
    fn slow_header_drip_does_not_reset_connection_deadline() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on(listener).unwrap();
        let mut stream = TcpStream::connect(&relay.addr).unwrap();
        stream.write_all(b"POST /slow").unwrap();
        wait_for_connections(&relay, 1);
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(500));
            let _ = stream.write_all(b"x");
        }
        wait_for_connections(&relay, 0);
    }

    #[test]
    fn fragmented_post_body_is_read_before_replying() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on(listener).unwrap();
        let mut stream = TcpStream::connect(&relay.addr).unwrap();
        stream
            .write_all(
                b"POST /fragmented HTTP/1.1\r\nHost: relay\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{",
            )
            .unwrap();
        // A fragment delayed for hundreds of milliseconds must still be read
        // while the absolute body deadline has not elapsed.
        std::thread::sleep(Duration::from_millis(600));
        stream.write_all(b"}").unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
    }

    #[test]
    fn body_bytes_do_not_count_against_incomplete_header_cap() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on(listener).unwrap();
        let body_len = MAX_HEAD + 1024;
        let head = format!(
            "POST /header-cap HTTP/1.1\r\nHost: relay\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
        );
        let mut stream = TcpStream::connect(&relay.addr).unwrap();
        stream
            .write_all(&head.as_bytes()[..head.len() - 1])
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        stream
            .write_all(&head.as_bytes()[head.len() - 1..])
            .unwrap();
        stream.write_all(&vec![b'x'; body_len]).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
    }

    #[test]
    fn oversized_post_is_rejected_with_http_400() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = Relay::on(listener).unwrap();
        let mut stream = TcpStream::connect(&relay.addr).unwrap();
        let declared = MAX_BODY + 1;
        write!(
            stream,
            "POST /too-big HTTP/1.1\r\nHost: relay\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream.write_all(&[b'x'; 1024]).unwrap();

        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 400 Bad Request"), "{out}");
    }
}
