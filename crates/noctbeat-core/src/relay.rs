//! WAN relay for Listen Along: a dumb room store. The host POSTs its
//! latest Broadcast to `/<key>`; followers GET the same path. No accounts,
//! no persistence — rooms expire when the host stops pushing.
//!
//! Deployed behind a TLS-terminating edge this turns the LAN-only
//! host/follower pair into one that works across the internet: the share
//! URL is `https://<relay>/<key>` and `Follower::join` fetches it directly.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Rooms idle longer than this are dropped — the host pushes ~1Hz, so a
/// minute and a half of silence means the session ended.
const ROOM_TTL: Duration = Duration::from_secs(90);
/// Broadcasts are small metadata JSON. Keeping the body cap tight bounds
/// memory abuse of the unauthenticated public relay (1024 rooms × 32 KiB).
const MAX_BODY: usize = 32 * 1024;
/// Hard cap on live rooms — the relay is unauthenticated, so without a
/// bound an uploader could allocate memory until the process dies.
const MAX_ROOMS: usize = 1024;
/// A follower that fetched within this window counts as listening.
const PEER_FRESH: Duration = Duration::from_secs(15);
/// Cap on tracked listeners per room — X-Forwarded-For is client-supplied
/// when there's no trusted edge, so unbounded keys would let one client
/// inflate the count and grow the map forever.
const MAX_PEERS: usize = 256;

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
        listener.set_nonblocking(true).ok()?;
        let addr = listener.local_addr().ok()?.to_string();
        let rooms: Arc<Mutex<HashMap<String, Room>>> = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&rooms);
        let a = Arc::clone(&alive);
        std::thread::spawn(move || {
            while a.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        let r2 = Arc::clone(&r);
                        std::thread::spawn(move || serve(stream, peer.ip().to_string(), &r2));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        });
        Some(Self { rooms, alive, addr })
    }

    /// Live room count (diagnostics/tests).
    pub fn rooms(&self) -> usize {
        self.rooms.lock().unwrap().len()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

fn serve(mut stream: TcpStream, ip: String, rooms: &Arc<Mutex<HashMap<String, Room>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::with_capacity(16 * 1024);
    let mut chunk = [0u8; 8192];
    // Read until the head is complete plus the declared body.
    let (head_end, content_len) = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_BODY + 8192 {
                    return;
                }
                if let Some(end) = find(&buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]);
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    // Reject oversized declarations up front — otherwise
                    // `end + 4 + len` can wrap usize and panic on the slice.
                    if len > MAX_BODY {
                        // Reject explicitly instead of closing mid-request:
                        // otherwise the edge reports a confusing 502 for a
                        // predictable client error.
                        let _ = reply(&mut stream, 400, b"{}");
                        return;
                    }
                    if buf.len() >= end + 4 + len {
                        break (end, len);
                    }
                    if len == 0 {
                        break (end, 0);
                    }
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut parts = head.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").trim_matches('/');
    let body = buf[head_end + 4..head_end + 4 + content_len].to_vec();
    let header = |name: &str| -> Option<String> {
        head.lines().find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix(&format!("{name}:"))
                .map(|v| v.trim().to_string())
        })
    };
    // Listener IDs distinguish friends sharing one NAT/IP. Without one
    // (older clients), fall back to the forwarded/IP identity used before.
    let peer_key = header("x-listener-id")
        .as_deref()
        .and_then(crate::listen::clean_listener_id)
        .unwrap_or_else(|| {
            header("x-forwarded-for")
                .and_then(|v| v.split(',').next().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or(ip)
        });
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
