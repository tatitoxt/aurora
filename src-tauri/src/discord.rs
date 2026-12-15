//! Discord Rich Presence over the local IPC socket.
//!
//! Disabled cleanly when branding.json has no `discordClientId` — there is
//! no Discord application to register against, so the feature stays hidden.
//! Connects lazily on the first update and backs off after failures instead
//! of hammering a Discord client that isn't running.

use discord_rich_presence::{
    activity::{Activity, ActivityType, Timestamps},
    DiscordIpc, DiscordIpcClient,
};
use noctbeat_core::media::{NowPlaying, PlaybackStatus};

const RETRY_SECS: u64 = 15;

pub struct DiscordRpc {
    client_id: String,
    client: Option<DiscordIpcClient>,
    /// Signature of the activity last pushed — reconnects and no-op ticks
    /// skip the socket write.
    last_sig: Option<String>,
    /// (position_ms, publish instant) of the last pushed activity. Discord
    /// advances that timestamp at 1×, so non-1× playback periodically needs
    /// a fresh publish even when no seek occurred.
    last_pub: Option<(u64, std::time::Instant)>,
    /// Last observed playing position and the rate in force since that
    /// observation. Comparing one short interval at a time detects real
    /// discontinuities without treating steady 0.5×/2× playback as a seek.
    last_seen: Option<(u64, std::time::Instant, f32)>,
    backoff_until: std::time::Instant,
}

impl DiscordRpc {
    pub fn new(client_id: &str) -> Self {
        Self {
            client_id: client_id.to_string(),
            client: None,
            last_sig: None,
            last_pub: None,
            last_seen: None,
            backoff_until: std::time::Instant::now(),
        }
    }

    /// Reflect `np` on Discord. `enabled` is the user's setting; the client
    /// is torn down when it flips off so toggling is immediate.
    pub fn update(&mut self, np: &NowPlaying, enabled: bool) {
        if !enabled || self.client_id.is_empty() {
            self.disconnect();
            return;
        }
        let jumped = self.position_jumped(np);
        let Some((sig, activity)) = build_activity(np) else {
            // Nothing playing: clear whatever we published.
            if self.client.is_some() && self.last_sig.is_some() {
                if let Some(c) = self.client.as_mut() {
                    if c.clear_activity().is_err() {
                        self.disconnect();
                        return;
                    }
                }
                self.last_sig = None;
                self.last_pub = None;
            }
            return;
        };
        // Discord's own timestamp always advances at 1×; its API cannot
        // represent a non-1× media clock. Seek detection therefore models
        // playback continuity, while timer drift is corrected separately at
        // the same visible-error threshold instead of being mistaken for a seek.
        let timer_drifted = self.timer_drifted(np);
        if self.last_sig.as_deref() == Some(sig.as_str()) && !jumped && !timer_drifted {
            return;
        }
        if self.client.is_none() && !self.connect() {
            return;
        }
        if let Some(c) = self.client.as_mut() {
            if c.set_activity(activity).is_ok() {
                self.last_sig = Some(sig);
                self.last_pub = Some((np.position_ms, std::time::Instant::now()));
            } else {
                // Discord went away (quit, socket rotated): retry next cycle.
                self.disconnect();
            }
        }
    }

    fn connect(&mut self) -> bool {
        if std::time::Instant::now() < self.backoff_until {
            return false;
        }
        match DiscordIpcClient::new(&self.client_id) {
            Ok(mut c) => match c.connect() {
                Ok(()) => {
                    self.client = Some(c);
                    true
                }
                Err(_) => {
                    self.backoff();
                    false
                }
            },
            Err(_) => {
                self.backoff();
                false
            }
        }
    }

    fn disconnect(&mut self) {
        if let Some(mut c) = self.client.take() {
            let _ = c.close();
        }
        self.last_sig = None;
        self.last_pub = None;
        self.last_seen = None;
    }

    /// Position moved discontinuously by more than 4 s from the previous
    /// observation: a seek or loop jump — republish so Discord's elapsed
    /// timer resets. Rate is applied only to the interval in which it was
    /// actually observed, so slowing down cannot erase a prior fast-played
    /// stretch and hide a rewind.
    fn position_jumped(&mut self, np: &NowPlaying) -> bool {
        if np.status != PlaybackStatus::Playing {
            self.last_seen = None;
            return false;
        }
        let now = std::time::Instant::now();
        let jumped = self
            .last_seen
            .map(|(pos, at, rate)| {
                let elapsed = at.elapsed().as_millis() as u64;
                let expected = pos + (elapsed as f32 * rate) as u64;
                np.position_ms.abs_diff(expected) > 4_000
            })
            .unwrap_or(false);
        self.last_seen = Some((np.position_ms, now, np.playback_rate.max(0.01)));
        jumped
    }

    /// Discord advances published timestamps at wall-clock 1×. At another
    /// playback speed the visible timer accumulates real drift even without
    /// a seek; republish once that error crosses the same 4 s threshold.
    fn timer_drifted(&self, np: &NowPlaying) -> bool {
        if np.status != PlaybackStatus::Playing {
            return false;
        }
        let Some((published_pos, published_at)) = self.last_pub else {
            return false;
        };
        let elapsed = published_at.elapsed().as_millis() as u64;
        let discord_position = published_pos + elapsed;
        np.position_ms.abs_diff(discord_position) > 4_000
    }

    fn backoff(&mut self) {
        self.backoff_until = std::time::Instant::now() + std::time::Duration::from_secs(RETRY_SECS);
    }
}

/// Map a now-playing snapshot to (signature, activity). None when there is
/// no track to show. The activity borrows `np`'s strings, so it cannot
/// outlive the snapshot — fine, it is written to the socket immediately.
fn build_activity<'a>(np: &'a NowPlaying) -> Option<(String, Activity<'a>)> {
    // Stopped keeps last-track metadata in the player — only Playing/Paused
    // are a presence worth publishing.
    if np.status == PlaybackStatus::Stopped {
        return None;
    }
    let t = np.track.as_ref()?;
    let playing = np.status == PlaybackStatus::Playing;
    let state: &str = if t.artist.is_empty() {
        "Unknown artist"
    } else {
        &t.artist
    };
    // Signature: identity + playback intent. Position is folded into the
    // timestamp rather than the signature so each tick isn't a new write.
    let sig = format!("{}|{}|{}", t.title, state, playing);
    let mut a = Activity::new()
        .activity_type(ActivityType::Listening)
        .details(&t.title)
        .state(state);
    if playing {
        // Timestamps::start is epoch SECONDS; milliseconds render a broken
        // elapsed timer in Discord.
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let start = (now_secs - (np.position_ms / 1000) as i64).max(0);
        a = a.timestamps(Timestamps::new().start(start));
    }
    Some((sig, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use noctbeat_core::media::Track;

    fn np(status: PlaybackStatus, pos_ms: u64) -> NowPlaying {
        NowPlaying {
            track: Some(Track {
                id: "t1".into(),
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                duration_ms: 200_000,
                artwork_url: String::new(),
            }),
            status,
            position_ms: pos_ms,
            playback_rate: 1.0,
            progressing: true,
            source_position_ms: None,
            source: "test".into(),
            updated_at_ms: 0,
        }
    }

    #[test]
    fn no_track_yields_no_activity() {
        let mut idle = np(PlaybackStatus::Stopped, 0);
        idle.track = None;
        assert!(build_activity(&idle).is_none());
    }

    #[test]
    fn stopped_with_retained_track_yields_no_activity() {
        // The player keeps the last track after stop — presence must clear.
        let stopped = np(PlaybackStatus::Stopped, 42_000);
        assert!(build_activity(&stopped).is_none());
    }

    #[test]
    fn paused_has_no_timestamps_signature_differs() {
        let playing = np(PlaybackStatus::Playing, 10_000);
        let paused = np(PlaybackStatus::Paused, 10_000);
        let (sig_p, _) = build_activity(&playing).unwrap();
        let (sig_s, _) = build_activity(&paused).unwrap();
        assert_ne!(sig_p, sig_s);
    }

    #[test]
    fn empty_artist_falls_back() {
        let mut p = np(PlaybackStatus::Playing, 0);
        p.track.as_mut().unwrap().artist = String::new();
        let (sig, _) = build_activity(&p).unwrap();
        assert!(sig.contains("Unknown artist"));
    }

    #[test]
    fn playback_rate_progress_is_not_mistaken_for_a_seek() {
        let mut rpc = DiscordRpc::new("client");
        let mut fast = np(PlaybackStatus::Playing, 10_000);
        fast.playback_rate = 2.0;
        rpc.last_seen = Some((
            10_000,
            std::time::Instant::now() - std::time::Duration::from_millis(1_000),
            2.0,
        ));
        fast.position_ms = 12_000;
        assert!(!rpc.position_jumped(&fast));

        rpc.last_seen = Some((
            10_000,
            std::time::Instant::now() - std::time::Duration::from_millis(1_000),
            2.0,
        ));
        fast.position_ms = 7_000;
        assert!(rpc.position_jumped(&fast));
    }

    #[test]
    fn slowing_down_does_not_hide_a_rewind() {
        let mut rpc = DiscordRpc::new("client");
        let mut slowed = np(PlaybackStatus::Playing, 10_000);
        slowed.playback_rate = 0.5;
        // The previous second was observed at 2× before the slowdown. The
        // continuous position would be near 12 s; 7.9 s is a real rewind even
        // though applying the new 0.5× rate retroactively would hide it.
        rpc.last_seen = Some((
            10_000,
            std::time::Instant::now() - std::time::Duration::from_millis(1_000),
            2.0,
        ));
        slowed.position_ms = 7_900;
        assert!(rpc.position_jumped(&slowed));
    }

    #[test]
    fn non_1x_playback_eventually_refreshes_discords_1x_timer() {
        let mut rpc = DiscordRpc::new("client");
        let mut fast = np(PlaybackStatus::Playing, 10_000);
        fast.playback_rate = 2.0;
        assert!(!rpc.timer_drifted(&fast));
        rpc.last_pub = Some((
            10_000,
            std::time::Instant::now() - std::time::Duration::from_millis(5_000),
        ));
        fast.position_ms = 20_000;
        assert!(rpc.timer_drifted(&fast));

        // Returning to 1× does not erase drift already accumulated at 2×.
        fast.playback_rate = 1.0;
        assert!(rpc.timer_drifted(&fast));

        fast.position_ms = 15_000;
        assert!(!rpc.timer_drifted(&fast));
    }
}
