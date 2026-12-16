//! Local playback engine: a queue of real audio files behind the same
//! `NowPlayingSource` interface as external players. Audio output is behind
//! the `AudioOut` trait so this module stays headless and unit-testable;
//! the Tauri shell provides a rodio implementation.

use crate::media::{
    now_ms, Control, MediaError, NowPlaying, NowPlayingSource, PlaybackStatus, Track,
};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub track: Track,
    /// Absolute path on disk. Empty for tracks resolved on demand (e.g. streams).
    pub path: String,
}

/// Audio device abstraction. Implementations must keep their own position
/// clock; `position_ms` is monotonic within the current `open` call.
pub trait AudioOut: Send + Sync {
    /// Open a file for playback; returns its duration in ms when known.
    fn open(&self, path: &str) -> Result<Option<u64>, String>;
    fn play(&self);
    fn pause(&self);
    fn position_ms(&self) -> u64;
    fn seek(&self, position_ms: u64) -> Result<(), String>;
    fn set_volume(&self, volume: f32);
    /// Playback speed multiplier (1.0 = normal). Sink-level: persists
    /// across `open` calls. Default: unsupported no-op.
    fn set_speed(&self, _speed: f32) {}
    /// True once the current file has finished playing.
    fn is_finished(&self) -> bool;
    /// Fade the current track out while `path` fades in on a second
    /// channel over `fade_ms`. Returns the next track's duration in ms
    /// when known. Default: unsupported — callers fall back to the hard
    /// cut on `is_finished`.
    fn crossfade_to(&self, _path: &str, _fade_ms: u64) -> Result<Option<u64>, String> {
        Err("crossfade unsupported".into())
    }
    /// Nonzero when `path` is already playing because a crossfade handed
    /// it off — the caller advances its cursor without re-opening audio.
    /// Returns the track's duration in ms (0 = unknown).
    fn take_crossfaded(&self, _path: &str) -> Option<u64> {
        None
    }
    /// Abort a pending crossfade (queue edited under it, stop, explicit
    /// cut): the fading-in channel stops and the current track's volume
    /// is restored. Default: nothing pending.
    fn cancel_crossfade(&self) {}
}

/// Queue repeat behaviour: `Off` stops at the end, `All` wraps to the
/// first item, `One` replays the current item when it finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// A silent `AudioOut` for tests and platforms without a device yet.
pub struct NullAudio {
    position_ms: std::sync::atomic::AtomicU64,
    playing: std::sync::atomic::AtomicBool,
    anchor_ms: std::sync::atomic::AtomicU64,
    duration_ms: std::sync::atomic::AtomicU64,
    /// f32 bits of the last requested speed — records calls for tests.
    speed_bits: std::sync::atomic::AtomicU64,
}

impl Default for NullAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl NullAudio {
    pub fn new() -> Self {
        Self {
            position_ms: 0.into(),
            playing: false.into(),
            anchor_ms: now_ms().into(),
            duration_ms: 0.into(),
            speed_bits: (1.0f32.to_bits() as u64).into(),
        }
    }
}

impl AudioOut for NullAudio {
    fn open(&self, _path: &str) -> Result<Option<u64>, String> {
        self.position_ms
            .store(0, std::sync::atomic::Ordering::SeqCst);
        self.playing
            .store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(None)
    }
    fn play(&self) {
        self.anchor_ms.store(
            now_ms() - self.position_ms.load(std::sync::atomic::Ordering::SeqCst),
            std::sync::atomic::Ordering::SeqCst,
        );
        self.playing
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    fn pause(&self) {
        self.position_ms
            .store(self.position_ms(), std::sync::atomic::Ordering::SeqCst);
        self.playing
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    fn position_ms(&self) -> u64 {
        if self.playing.load(std::sync::atomic::Ordering::SeqCst) {
            now_ms() - self.anchor_ms.load(std::sync::atomic::Ordering::SeqCst)
        } else {
            self.position_ms.load(std::sync::atomic::Ordering::SeqCst)
        }
    }
    fn seek(&self, position_ms: u64) -> Result<(), String> {
        self.position_ms
            .store(position_ms, std::sync::atomic::Ordering::SeqCst);
        if self.playing.load(std::sync::atomic::Ordering::SeqCst) {
            self.anchor_ms
                .store(now_ms() - position_ms, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }
    fn set_volume(&self, _volume: f32) {}
    fn set_speed(&self, speed: f32) {
        self.speed_bits
            .store(speed.to_bits() as u64, std::sync::atomic::Ordering::SeqCst);
    }
    fn is_finished(&self) -> bool {
        let dur = self.duration_ms.load(std::sync::atomic::Ordering::SeqCst);
        dur > 0 && self.position_ms() >= dur
    }
}

/// Turns a queue item into a playable file path — e.g. resolves a
/// `remote:` pseudo-path into a downloaded stream file. Err aborts the
/// play; the item stays queued for a retry.
pub type PathResolver = Box<dyn Fn(&QueueItem) -> Result<String, String> + Send + Sync>;

/// Slowest playback speed exposed to users and desktop integrations.
pub const MIN_SPEED: f32 = 0.5;
/// Fastest playback speed exposed to users and desktop integrations.
pub const MAX_SPEED: f32 = 2.0;

/// Player state machine: queue + transport, delegating I/O to `AudioOut`.
pub struct LocalPlayer {
    audio: std::sync::Arc<dyn AudioOut>,
    queue: Vec<QueueItem>,
    index: Option<usize>,
    status: PlaybackStatus,
    resolver: Option<PathResolver>,
    shuffle: bool,
    repeat: RepeatMode,
    volume: f32,
    /// Playback speed multiplier — survives track changes (sink-level).
    speed: f32,
    /// xorshift64 state for shuffle picks — avoids pulling in `rand`
    /// for one call site.
    rng: u64,
    /// Whether the audio stream is open for the current index. False
    /// after a session restore: the queue and position exist but no
    /// file (or remote stream) is touched until the user presses play.
    loaded: bool,
    /// Position to seek to when a restored (not yet loaded) track starts.
    resume_position_ms: u64,
    /// Crossfade length in ms; 0 keeps the hard cut between tracks.
    xfade_ms: u64,
    /// Queue index the audio backend is already fading in for the
    /// natural advance — `advance(1)` jumps straight to it.
    xfade_armed: Option<usize>,
    /// Duration reported by `open` for the playing track (needed to know
    /// when the fade-out window starts).
    current_duration_ms: Option<u64>,
    /// End-of-track sleep timer: pause instead of advancing when the current
    /// track finishes naturally. Manual skips leave it armed; the natural end
    /// consumes it and latches `end_pause_fired` for the app layer.
    pause_at_end: bool,
    /// Set once when the end-of-track timer fired, until the app layer
    /// consumes it to clear the persisted setting.
    end_pause_fired: bool,
    /// Paths explicitly lined up with Play next, front-first: an explicit
    /// choice outranks shuffle picks and sequence position alike. Stored
    /// by path and resolved lazily at advance time, so queue mutations
    /// never need to maintain it — entries whose track left the queue
    /// are simply dropped when reached.
    priority: std::collections::VecDeque<String>,
}

impl LocalPlayer {
    pub fn new(audio: std::sync::Arc<dyn AudioOut>) -> Self {
        Self {
            audio,
            queue: Vec::new(),
            index: None,
            status: PlaybackStatus::Stopped,
            resolver: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            volume: 1.0,
            speed: 1.0,
            rng: now_ms() | 1,
            loaded: false,
            resume_position_ms: 0,
            xfade_ms: 0,
            xfade_armed: None,
            pause_at_end: false,
            end_pause_fired: false,
            current_duration_ms: None,
            priority: std::collections::VecDeque::new(),
        }
    }

    /// Crossfade length in ms for natural track advance; 0 disables.
    pub fn set_crossfade_ms(&mut self, ms: u64) {
        self.xfade_ms = ms;
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Playback speed multiplier, clamped to a sane musical range
    /// (0.5–2.0 covers slowed/nightcore territory).
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = if speed.is_finite() {
            speed.clamp(MIN_SPEED, MAX_SPEED)
        } else {
            1.0
        };
        self.audio.set_speed(self.speed);
    }

    /// Next queue index under shuffle: any slot except the current one.
    fn shuffled_index(&mut self) -> usize {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let r = (self.rng.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as usize;
        let n = self.queue.len();
        let pick = r % n;
        if Some(pick) == self.index && n > 1 {
            (pick + 1) % n
        } else {
            pick
        }
    }

    /// Install a resolver consulted every time an item is opened — play,
    /// auto-advance and device-swap reopen alike. Without one the item's
    /// own `path` is used verbatim.
    pub fn set_resolver(&mut self, resolver: PathResolver) {
        self.resolver = Some(resolver);
    }

    /// The on-disk path `audio` should open for `item`.
    fn item_path(&self, item: &QueueItem) -> Result<String, String> {
        match &self.resolver {
            Some(r) => r(item),
            None => Ok(item.path.clone()),
        }
    }

    pub fn queue(&self) -> &[QueueItem] {
        &self.queue
    }

    pub fn current_index(&self) -> Option<usize> {
        self.index
    }

    pub fn status(&self) -> PlaybackStatus {
        self.status
    }

    /// Arm or disarm the end-of-track sleep timer.
    pub fn set_pause_at_end(&mut self, armed: bool) {
        self.pause_at_end = armed;
        if armed && self.xfade_armed.take().is_some() {
            // A fade armed before the timer must not leak the next track
            // past the natural end: abort it so the current track finishes
            // cleanly instead of playing on under the paused state.
            self.audio.cancel_crossfade();
        }
    }

    /// Consume the one-shot fired latch: the app layer clears the persisted
    /// setting after observing it, so a re-sync cannot re-arm the timer.
    pub fn take_end_pause_fired(&mut self) -> bool {
        std::mem::take(&mut self.end_pause_fired)
    }

    pub fn set_queue(&mut self, items: Vec<QueueItem>) {
        // Stop any in-flight playback first: otherwise the old track keeps
        // sounding while the player reports Stopped.
        self.audio.pause();
        self.audio.cancel_crossfade();
        self.queue = items;
        self.index = None;
        self.loaded = false;
        self.resume_position_ms = 0;
        self.xfade_armed = None;
        self.current_duration_ms = None;
        self.status = PlaybackStatus::Stopped;
    }

    pub fn add(&mut self, item: QueueItem) {
        self.queue.push(item);
    }

    /// Drop the item at `index`, keeping the cursor on the same track.
    /// Removing the selected item is rejected whether it is loaded or
    /// merely restored — pause or switch tracks first.
    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        if index >= self.queue.len() {
            return Err(format!("no item at index {index}"));
        }
        if self.index == Some(index) {
            return Err("cannot remove the selected track".into());
        }
        self.queue.remove(index);
        // An armed fade may be fading in exactly this (or a shifted)
        // queue item — kill it so removed audio can't keep playing.
        self.audio.cancel_crossfade();
        self.xfade_armed = None;
        if let Some(i) = self.index {
            if index < i {
                self.index = Some(i - 1);
            }
        }
        Ok(())
    }

    /// Move the item at `from` to `to`, shifting the ones in between and
    /// keeping the cursor on the same track.
    pub fn move_item(&mut self, from: usize, to: usize) -> Result<(), String> {
        let len = self.queue.len();
        if from >= len || to >= len {
            return Err(format!(
                "queue move out of bounds: {from} -> {to} (len {len})"
            ));
        }
        if from == to {
            return Ok(());
        }
        let item = self.queue.remove(from);
        self.queue.insert(to, item);
        self.audio.cancel_crossfade();
        self.xfade_armed = None;
        if let Some(i) = self.index {
            self.index = Some(if i == from {
                to
            } else if from < to && i > from && i <= to {
                i - 1
            } else if to < from && i >= to && i < from {
                i + 1
            } else {
                i
            });
        }
        Ok(())
    }

    /// Record an explicit Play next request, deduplicated: lining the
    /// same track up twice moves its request to the front rather than
    /// replaying the track after the others were consumed.
    fn prioritize(&mut self, path: &str) {
        self.priority.retain(|p| p != path);
        self.priority.push_front(path.to_string());
    }

    /// Drop any pending Play next request for `path` — e.g. the user
    /// sent it to the end of the queue, so it must not jump ahead.
    fn deprioritize(&mut self, path: &str) {
        self.priority.retain(|p| p != path);
    }

    /// Insert `item` right after the playing track so it plays next.
    /// A path already in the queue moves there instead of duplicating —
    /// the ask was "play this next", not "queue it twice". The playing
    /// track itself is already as next as it gets.
    pub fn add_next(&mut self, item: QueueItem) {
        if let Some(pos) = self.queue.iter().position(|i| i.path == item.path) {
            if Some(pos) == self.index {
                return;
            }
            self.prioritize(&item.path.clone());
            let it = self.queue.remove(pos);
            if let Some(i) = self.index {
                if pos < i {
                    self.index = Some(i - 1);
                }
            }
            let target = self.index.map(|i| i + 1).unwrap_or(0);
            self.queue.insert(target.min(self.queue.len()), it);
        } else {
            self.prioritize(&item.path.clone());
            let target = self.index.map(|i| i + 1).unwrap_or(0).min(self.queue.len());
            self.queue.insert(target, item);
        }
        // What plays next just changed: an armed fade into the old next
        // track would cut in the wrong song.
        self.audio.cancel_crossfade();
        self.xfade_armed = None;
    }

    /// Move the queue entry at `index` into a lined-up position: right
    /// after the playing track (`next`) or to the very end. Index-based,
    /// unlike `add_next`/`add_end`: when the same file sits in the queue
    /// twice, the user means the exact row they clicked — not whichever
    /// copy a path lookup happens to find first. The playing row itself
    /// is a no-op everywhere.
    pub fn promote_index(&mut self, index: usize, next: bool) -> Result<(), String> {
        let len = self.queue.len();
        if index >= len {
            return Err(format!("no item at index {index}"));
        }
        if Some(index) == self.index {
            return Ok(());
        }
        if next {
            let path = self.queue[index].path.clone();
            self.prioritize(&path);
            // Desired final position is right after the cursor; a source
            // ahead of the cursor drags it down one slot on removal.
            let target = match self.index {
                Some(i) => {
                    if index < i {
                        i
                    } else {
                        i + 1
                    }
                }
                None => 0,
            };
            self.move_item(index, target)?;
        } else {
            let path = self.queue[index].path.clone();
            self.deprioritize(&path);
            self.move_item(index, len - 1)?;
        }
        Ok(())
    }

    /// Append `item` at the end of the queue. A path already in the
    /// queue moves to the end instead of duplicating; the playing track
    /// itself stays put — moving it would reorder live playback.
    pub fn add_end(&mut self, item: QueueItem) {
        self.deprioritize(&item.path.clone());
        if let Some(pos) = self.queue.iter().position(|i| i.path == item.path) {
            if Some(pos) == self.index {
                return;
            }
            let len = self.queue.len();
            if pos != len - 1 {
                let _ = self.move_item(pos, len - 1);
            }
        } else {
            self.queue.push(item);
        }
    }

    pub fn clear(&mut self) {
        self.audio.pause();
        self.audio.cancel_crossfade();
        self.priority.clear();
        self.queue.clear();
        self.index = None;
        self.loaded = false;
        self.resume_position_ms = 0;
        self.xfade_armed = None;
        self.current_duration_ms = None;
        self.status = PlaybackStatus::Stopped;
    }

    /// Load and start the queue item at `index`.
    pub fn play_index(&mut self, index: usize) -> Result<(), String> {
        let item = self
            .queue
            .get(index)
            .cloned()
            .ok_or_else(|| format!("no item at index {index}"))?;
        let path = self.item_path(&item)?;
        self.xfade_armed = None;
        if let Some(d) = self.audio.take_crossfaded(&path) {
            // The fade already swapped this file onto the live channel.
            self.current_duration_ms = (d > 0).then_some(d);
        } else {
            self.current_duration_ms = self.audio.open(&path)?;
            self.audio.play();
        }
        self.index = Some(index);
        self.loaded = true;
        self.resume_position_ms = 0;
        self.status = PlaybackStatus::Playing;
        Ok(())
    }

    /// Replace the queue and start playing `index` atomically: the file
    /// is decoded before any player state changes, so an undecodable or
    /// missing track leaves the current queue and playback untouched
    /// instead of wiping the listener's session.
    pub fn play_new_queue(&mut self, items: Vec<QueueItem>, index: usize) -> Result<(), String> {
        let item = items
            .get(index)
            .cloned()
            .ok_or_else(|| format!("no item at index {index}"))?;
        let path = self.item_path(&item)?;
        // `open` decodes before touching anything, so on the error path
        // nothing — including an in-flight fade — is disturbed.
        let duration = if let Some(d) = self.audio.take_crossfaded(&path) {
            (d > 0).then_some(d)
        } else {
            self.audio.open(&path)?
        };
        // Selecting a track is an explicit play action: a fade promoted
        // while paused (pause silences both channels) must still resume.
        self.audio.play();
        self.xfade_armed = None;
        // Play next requests belonged to the queue being replaced —
        // carrying them over would jump the new playlist's order when
        // it happens to contain a previously lined-up file.
        self.priority.clear();
        self.queue = items;
        self.current_duration_ms = duration;
        self.index = Some(index);
        self.loaded = true;
        self.resume_position_ms = 0;
        self.status = PlaybackStatus::Playing;
        Ok(())
    }

    /// Restore a persisted session: queue, repeat and shuffle modes and
    /// the current item paused at `position_ms` — without opening any
    /// audio (remote items are not re-downloaded at startup). The first
    /// PlayPause loads the file and seeks to `position_ms`.
    pub fn restore(
        &mut self,
        items: Vec<QueueItem>,
        index: Option<usize>,
        position_ms: u64,
        repeat: RepeatMode,
        shuffle: bool,
    ) {
        self.set_queue(items);
        self.repeat = repeat;
        self.shuffle = shuffle;
        if let Some(i) = index {
            if i < self.queue.len() {
                self.index = Some(i);
                self.status = PlaybackStatus::Paused;
                self.loaded = false;
                self.resume_position_ms = position_ms;
            }
        }
    }

    /// Queue + cursor + position for persisting the session. Position
    /// comes from the resume marker while nothing is loaded.
    pub fn session(&self) -> (&[QueueItem], Option<usize>, u64, RepeatMode, bool) {
        let pos = if self.loaded {
            self.audio.position_ms()
        } else {
            self.resume_position_ms
        };
        (&self.queue, self.index, pos, self.repeat, self.shuffle)
    }

    pub fn seek(&mut self, position_ms: u64) -> Result<(), String> {
        self.xfade_armed = None;
        if !self.loaded {
            self.resume_position_ms = position_ms;
            return Ok(());
        }
        self.audio.seek(position_ms)
    }

    /// Pause and report Stopped. Queue and index are kept so the next
    /// PlayPause resumes the same track from the start (MPRIS Stop).
    pub fn stop(&mut self) {
        self.audio.pause();
        let _ = self.audio.seek(0);
        self.resume_position_ms = 0;
        self.status = PlaybackStatus::Stopped;
    }

    /// Current playback position without ticking side effects. While a
    /// restored track is still unloaded this is the saved resume point,
    /// so relative seeks and Previous's >3s restart rule start right.
    pub fn position_ms(&self) -> u64 {
        if self.loaded {
            self.audio.position_ms()
        } else {
            self.resume_position_ms
        }
    }

    /// Snapshot `(position_ms, was_playing)` of the current track. Must be
    /// taken before the audio stream is swapped — after `set_device` the new
    /// stream reports position 0.
    pub fn reopen_snapshot(&self) -> (u64, bool) {
        (
            self.audio.position_ms(),
            self.status == PlaybackStatus::Playing,
        )
    }

    /// Re-open the current track at `position_ms` after the output device
    /// was swapped. Resumes playback only when `playing` is true. Callers
    /// hold the player lock across the swap so the poller never observes
    /// the empty stream.
    pub fn reopen_current(&mut self, position_ms: u64, playing: bool) -> Result<(), String> {
        let Some(i) = self.index else { return Ok(()) };
        let Some(item) = self.queue.get(i).cloned() else {
            return Ok(());
        };
        if item.path.is_empty() || !self.loaded {
            return Ok(());
        }
        let path = self.item_path(&item)?;
        self.audio.open(&path)?;
        self.audio.seek(position_ms)?;
        if playing {
            self.audio.play();
        }
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        self.audio.set_volume(self.volume);
    }

    fn advance(&mut self, dir: i64) -> Result<(), String> {
        // Nothing playing yet: Next simply starts the queue — shuffle and
        // fade bookkeeping are meaningless without a current track, and
        // Play next inserts landed at the front anyway.
        let Some(i) = self.index else {
            if self.queue.is_empty() {
                return Err("empty queue".into());
            }
            // Starting the queue on a lined-up track consumes its request —
            // Play next inserts land at the front, and leaving the entry
            // pending would replay the track once later requests are
            // consumed.
            if let Some(first) = self.queue.first() {
                if self.priority.front() == Some(&first.path) {
                    self.priority.pop_front();
                }
            }
            return self.play_index(0);
        };
        // Priority candidates — armed fade, explicit Play next, shuffle
        // pick — each try once; a failure drops into the forward scan
        // resuming past the failed candidate instead of stopping dead.
        let mut scan_start: Option<i64> = None;
        let mut ring_pick = false;
        if dir == 1 {
            if let Some(armed) = self.xfade_armed.take() {
                // A fade armed into the priority track consumes its entry.
                if let Some(item) = self.queue.get(armed) {
                    if self.priority.front() == Some(&item.path) {
                        self.priority.pop_front();
                    }
                }
                if self.play_index(armed).is_ok() {
                    return Ok(());
                }
                scan_start = Some(armed as i64 + 1);
                ring_pick = self.shuffle;
            } else {
                // An explicit Play next outranks shuffle picks and sequence
                // position alike. Stale entries — their track left the queue
                // — and the playing track itself are dropped as reached.
                while let Some(front) = self.priority.front().cloned() {
                    match self.queue.iter().position(|q| q.path == front) {
                        Some(pos) if pos != i => {
                            self.priority.pop_front();
                            if self.play_index(pos).is_ok() {
                                return Ok(());
                            }
                            // Undecodable: consumed above; the scan resumes
                            // past it rather than dying on the pick.
                            scan_start = Some(pos as i64 + 1);
                            break;
                        }
                        _ => {
                            self.priority.pop_front();
                        }
                    }
                }
                if scan_start.is_none() && self.shuffle && self.queue.len() > 1 {
                    let pick = self.shuffled_index();
                    if self.play_index(pick).is_ok() {
                        return Ok(());
                    }
                    scan_start = Some(pick as i64 + 1);
                    ring_pick = true;
                }
            }
        }
        // Walk the queue skipping tracks that fail to decode: a corrupt
        // file mid-album must not stop playback dead. `open` decodes
        // before touching state, so a failed candidate leaves the cursor
        // untouched and the scan can simply continue. Bounded by the
        // queue length (+1 for the wrap) so a queue of pure corrupt
        // files terminates instead of looping.
        let len = self.queue.len() as i64;
        let mut cursor = scan_start.unwrap_or(i as i64 + dir);
        // Repeat-all may wrap once; a failed shuffle pick may too, since
        // shuffle has no fixed order — every position is equally valid.
        // The same applies to a fade armed by a shuffle pick gone bad.
        let wrap_allowed = dir == 1 && (self.repeat == RepeatMode::All || ring_pick);
        let mut wrapped = false;
        let mut attempts = 0i64;
        loop {
            attempts += 1;
            if attempts > len + 1 {
                return Err("end of queue".into());
            }
            if cursor < 0 || cursor >= len {
                if dir == 1 && wrap_allowed && !self.queue.is_empty() && !wrapped {
                    cursor = 0;
                    wrapped = true;
                    continue;
                }
                return Err("end of queue".into());
            }
            // The track that just finished is never a valid next song
            // unless repeat-all explicitly re-wraps the queue onto it —
            // single-track repetition is repeat-one's job.
            if cursor == i as i64 && self.repeat != RepeatMode::All {
                cursor += dir;
                continue;
            }
            match self.play_index(cursor as usize) {
                Ok(()) => return Ok(()),
                Err(_) => cursor += dir,
            }
        }
    }

    /// Poll that also advances the queue when a track finished.
    pub fn tick(&mut self) -> NowPlaying {
        self.arm_crossfade();
        if self.status == PlaybackStatus::Playing && self.audio.is_finished() {
            if self.pause_at_end {
                // End-of-track sleep timer: pause on the finished track
                // instead of advancing or repeating. Pausing takes the
                // player out of this branch, so the latch cannot re-fire.
                self.pause_at_end = false;
                self.end_pause_fired = true;
                self.xfade_armed = None;
                self.audio.pause();
                self.audio.cancel_crossfade();
                self.status = PlaybackStatus::Paused;
            } else if self.repeat == RepeatMode::One {
                if let Some(i) = self.index {
                    if self.play_index(i).is_err() {
                        self.status = PlaybackStatus::Stopped;
                    }
                }
            } else {
                let _ = self.advance(1).map_err(|_| {
                    self.status = PlaybackStatus::Stopped;
                });
            }
        }
        self.snapshot()
    }

    /// Inside the fade-out window of the current track, hand the next
    /// queue item to the audio backend so it can start the overlap. The
    /// armed index is recorded up front so a failed arm never retries
    /// (and possibly re-downloads a remote item) on every poll.
    fn arm_crossfade(&mut self) {
        if self.xfade_ms == 0
            || self.status != PlaybackStatus::Playing
            || !self.loaded
            || self.xfade_armed.is_some()
            || self.repeat == RepeatMode::One
            || self.pause_at_end
        {
            return;
        }
        let Some(dur) = self.current_duration_ms else {
            return;
        };
        let pos = self.audio.position_ms();
        if dur == 0 || pos.saturating_add(self.xfade_ms) < dur {
            return;
        }
        let Some(i) = self.index else { return };
        let priority_next = self
            .priority
            .front()
            .and_then(|f| self.queue.iter().position(|q| &q.path == f))
            .filter(|&pos| pos != i);
        let next = if let Some(pos) = priority_next {
            pos
        } else if self.shuffle && self.queue.len() > 1 {
            self.shuffled_index()
        } else if i + 1 < self.queue.len() {
            i + 1
        } else if self.repeat == RepeatMode::All && !self.queue.is_empty() {
            0
        } else {
            return;
        };
        self.xfade_armed = Some(next);
        if let Some(item) = self.queue.get(next).cloned() {
            if let Ok(path) = self.item_path(&item) {
                let _ = self.audio.crossfade_to(&path, self.xfade_ms);
            }
        }
    }

    fn snapshot(&self) -> NowPlaying {
        NowPlaying {
            track: self
                .index
                .and_then(|i| self.queue.get(i))
                .map(|q| q.track.clone()),
            status: self.status,
            position_ms: self.position_ms(),
            playback_rate: self.speed,
            progressing: self.status == PlaybackStatus::Playing,
            source_position_ms: None,
            source: "local".into(),
            updated_at_ms: now_ms(),
        }
    }
}

impl NowPlayingSource for LocalPlayer {
    fn name(&self) -> &'static str {
        "local"
    }
    fn poll(&mut self) -> Result<NowPlaying, MediaError> {
        Ok(self.tick())
    }
    fn control(&mut self, cmd: Control) -> Result<(), MediaError> {
        match cmd {
            Control::PlayPause => match self.status {
                PlaybackStatus::Playing => {
                    self.audio.pause();
                    self.status = PlaybackStatus::Paused;
                    Ok(())
                }
                PlaybackStatus::Paused => {
                    if !self.loaded {
                        // Restored session: open the file only now, then
                        // honor the seek the user saved (play_index
                        // clears the marker, so read it first).
                        let i = self.index.unwrap_or(0);
                        let resume = self.resume_position_ms;
                        self.play_index(i).map_err(MediaError::Control)?;
                        if resume > 0 {
                            let _ = self.audio.seek(resume);
                        }
                        return Ok(());
                    }
                    self.audio.play();
                    self.status = PlaybackStatus::Playing;
                    Ok(())
                }
                PlaybackStatus::Stopped => self
                    .play_index(self.index.unwrap_or(0))
                    .map_err(MediaError::Control),
            },
            Control::Next => self
                .advance(1)
                .map_err(|e| MediaError::Control(e.to_string())),
            Control::Previous => {
                // Convention: >3s in, restart the track; else go back.
                // self.seek (not audio.seek): an unloaded restored track
                // restarts by zeroing the resume marker.
                if self.position_ms() > 3_000 {
                    self.seek(0).map_err(MediaError::Control)
                } else {
                    self.advance(-1)
                        .map_err(|e| MediaError::Control(e.to_string()))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn item(title: &str) -> QueueItem {
        QueueItem {
            track: Track {
                id: title.into(),
                title: title.into(),
                artist: "A".into(),
                album: "B".into(),
                artwork_url: String::new(),
                duration_ms: 60_000,
            },
            path: format!("/music/{title}.mp3"),
        }
    }

    struct FakeAudio {
        pos: AtomicU64,
        playing: std::sync::atomic::AtomicBool,
        finished: std::sync::atomic::AtomicBool,
        opened: std::sync::Mutex<Vec<String>>,
        xfaded: std::sync::Mutex<Option<(String, u64)>>,
        speed_bits: AtomicU64,
        fail_open: std::sync::atomic::AtomicBool,
    }
    impl FakeAudio {
        fn new() -> Self {
            Self {
                pos: 0.into(),
                playing: false.into(),
                finished: false.into(),
                opened: vec![].into(),
                xfaded: None.into(),
                speed_bits: (1.0f32.to_bits() as u64).into(),
                fail_open: false.into(),
            }
        }
    }
    impl AudioOut for FakeAudio {
        fn open(&self, path: &str) -> Result<Option<u64>, String> {
            if self.fail_open.load(Ordering::SeqCst) || path.contains("corrupt") {
                return Err("decode failed".into());
            }
            self.opened.lock().unwrap().push(path.into());
            self.pos.store(0, Ordering::SeqCst);
            self.finished.store(false, Ordering::SeqCst);
            Ok(Some(60_000))
        }
        fn play(&self) {
            self.playing.store(true, Ordering::SeqCst);
        }
        fn pause(&self) {
            self.playing.store(false, Ordering::SeqCst);
        }
        fn position_ms(&self) -> u64 {
            self.pos.load(Ordering::SeqCst)
        }
        fn seek(&self, p: u64) -> Result<(), String> {
            self.pos.store(p, Ordering::SeqCst);
            Ok(())
        }
        fn set_volume(&self, _v: f32) {}
        fn set_speed(&self, v: f32) {
            self.speed_bits.store(v.to_bits() as u64, Ordering::SeqCst);
        }
        fn is_finished(&self) -> bool {
            self.finished.load(Ordering::SeqCst)
        }
        fn crossfade_to(&self, path: &str, _fade_ms: u64) -> Result<Option<u64>, String> {
            *self.xfaded.lock().unwrap() = Some((path.into(), 60_000));
            Ok(Some(60_000))
        }
        fn take_crossfaded(&self, path: &str) -> Option<u64> {
            // Like `RodioOut`, a non-matching path leaves the fade pending.
            let mut g = self.xfaded.lock().unwrap();
            match g.as_ref() {
                Some(x) if x.0 == path => g.take().map(|x| x.1),
                _ => None,
            }
        }
        fn cancel_crossfade(&self) {
            *self.xfaded.lock().unwrap() = None;
        }
    }

    fn player() -> (LocalPlayer, Arc<FakeAudio>) {
        let audio = Arc::new(FakeAudio::new());
        (LocalPlayer::new(audio.clone()), audio)
    }

    #[test]
    fn empty_queue_reports_stopped() {
        let (mut p, _) = player();
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Stopped);
        assert!(np.track.is_none());
    }

    #[test]
    fn play_index_opens_file_and_reports_track() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(1).unwrap();
        assert_eq!(audio.opened.lock().unwrap()[0], "/music/two.mp3");
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Playing);
        assert_eq!(np.track.unwrap().title, "two");
    }

    #[test]
    fn play_index_out_of_range_errors() {
        let (mut p, _) = player();
        p.set_queue(vec![item("one")]);
        assert!(p.play_index(5).is_err());
    }

    #[test]
    fn play_pause_toggles() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one")]);
        p.play_index(0).unwrap();
        p.control(Control::PlayPause).unwrap();
        assert!(!audio.playing.load(Ordering::SeqCst));
        assert_eq!(p.tick().status, PlaybackStatus::Paused);
        p.control(Control::PlayPause).unwrap();
        assert!(audio.playing.load(Ordering::SeqCst));
    }

    #[test]
    fn next_and_previous_walk_the_queue() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        p.play_index(0).unwrap();
        p.control(Control::Next).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "b");
        p.control(Control::Next).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "c");
        assert!(p.control(Control::Next).is_err()); // end of queue
                                                    // Previous within 3s boundary: position 0 → go to previous track.
        p.control(Control::Previous).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "b");
    }

    #[test]
    fn shuffle_advances_to_valid_varied_indices() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d"), item("e")]);
        p.play_index(0).unwrap();
        p.set_shuffle(true);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..30 {
            p.control(Control::Next).unwrap();
            let i = p.current_index().unwrap();
            assert!(i < 5);
            seen.insert(i);
        }
        assert!(seen.len() > 1, "shuffle should visit more than one track");
    }

    #[test]
    fn previous_restarts_track_when_past_3s() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.play_index(1).unwrap();
        audio.pos.store(10_000, Ordering::SeqCst);
        p.control(Control::Previous).unwrap();
        assert_eq!(audio.position_ms(), 0);
        assert_eq!(p.tick().track.unwrap().title, "b");
    }

    #[test]
    fn finished_track_auto_advances() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.play_index(0).unwrap();
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.track.unwrap().title, "b");
        assert_eq!(np.status, PlaybackStatus::Playing);
    }

    #[test]
    fn finished_last_track_stops() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a")]);
        p.play_index(0).unwrap();
        audio.finished.store(true, Ordering::SeqCst);
        assert_eq!(p.tick().status, PlaybackStatus::Stopped);
    }

    #[test]
    fn stop_pauses_and_keeps_queue() {
        let (mut p, _audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.play_index(0).unwrap();
        p.stop();
        assert_eq!(p.status(), PlaybackStatus::Stopped);
        assert_eq!(p.current_index(), Some(0));
        // PlayPause from Stopped resumes the same track.
        p.control(Control::PlayPause).unwrap();
        assert_eq!(p.status(), PlaybackStatus::Playing);
        assert_eq!(p.current_index(), Some(0));
    }

    #[test]
    fn restore_pauses_without_opening_and_resumes_at_position() {
        let (mut p, audio) = player();
        p.restore(
            vec![item("a"), item("b")],
            Some(1),
            12_000,
            RepeatMode::All,
            true,
        );
        assert_eq!(p.status(), PlaybackStatus::Paused);
        assert_eq!(p.current_index(), Some(1));
        // Nothing opened or downloaded yet; snapshot reports saved pos.
        assert!(audio.opened.lock().unwrap().is_empty());
        assert_eq!(p.tick().position_ms, 12_000);
        let (_, i, pos, repeat, shuffle) = p.session();
        assert_eq!(
            (i, pos, repeat, shuffle),
            (Some(1), 12_000, RepeatMode::All, true)
        );
        // Seeking before playback moves the resume marker.
        p.seek(15_000).unwrap();
        p.control(Control::PlayPause).unwrap();
        assert_eq!(p.status(), PlaybackStatus::Playing);
        assert_eq!(audio.opened.lock().unwrap()[0], "/music/b.mp3");
        assert_eq!(audio.pos.load(Ordering::SeqCst), 15_000);
    }

    #[test]
    fn restored_session_transport_uses_saved_position() {
        let (mut p, _audio) = player();
        p.restore(
            vec![item("a"), item("b")],
            Some(1),
            12_000,
            RepeatMode::Off,
            false,
        );
        // Relative-seek math and Previous's >3s rule see the saved point.
        assert_eq!(p.position_ms(), 12_000);
        p.control(Control::Previous).unwrap(); // >3s in → restart, not prev
        assert_eq!(p.current_index(), Some(1));
        assert_eq!(p.position_ms(), 0);
        // Stop clears the saved position so a re-saved session keeps 0.
        p.restore(
            vec![item("a"), item("b")],
            Some(1),
            12_000,
            RepeatMode::Off,
            false,
        );
        p.stop();
        assert_eq!(p.session().2, 0);
        assert_eq!(p.status(), PlaybackStatus::Stopped);
    }

    #[test]
    fn repeat_one_replays_finished_track() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.set_repeat(RepeatMode::One);
        p.play_index(0).unwrap();
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.track.unwrap().title, "a");
        assert_eq!(np.status, PlaybackStatus::Playing);
        // Re-opened from the top.
        assert_eq!(audio.opened.lock().unwrap().len(), 2);
    }

    #[test]
    fn repeat_all_wraps_next_and_finish() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.set_repeat(RepeatMode::All);
        p.play_index(1).unwrap();
        // Manual next wraps to the head.
        p.control(Control::Next).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "a");
        // Finishing the last track wraps too.
        p.play_index(1).unwrap();
        audio.finished.store(true, Ordering::SeqCst);
        assert_eq!(p.tick().track.unwrap().title, "a");
    }

    #[test]
    fn volume_is_tracked_and_clamped() {
        let (mut p, _) = player();
        p.set_volume(0.4);
        assert_eq!(p.volume(), 0.4);
        p.set_volume(7.0);
        assert_eq!(p.volume(), 1.0);
    }

    #[test]
    fn speed_is_tracked_clamped_and_propagated() {
        let (mut p, audio) = player();
        p.set_speed(1.25);
        assert_eq!(p.speed(), 1.25);
        assert_eq!(
            f32::from_bits(audio.speed_bits.load(Ordering::SeqCst) as u32),
            1.25
        );
        assert_eq!(p.snapshot().playback_rate, 1.25);
        p.set_speed(9.0);
        assert_eq!(p.speed(), 2.0);
        p.set_speed(0.1);
        assert_eq!(p.speed(), 0.5);
        p.set_speed(f32::NAN);
        assert_eq!(p.speed(), 1.0);
        assert_eq!(p.snapshot().playback_rate, 1.0);
    }

    #[test]
    fn clear_stops_and_empties() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a")]);
        p.play_index(0).unwrap();
        p.clear();
        assert!(p.queue().is_empty());
        assert_eq!(p.tick().status, PlaybackStatus::Stopped);
    }

    #[test]
    fn reopen_current_resumes_at_position() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.play_index(1).unwrap();
        audio.pos.store(12_000, Ordering::SeqCst);
        let (pos, playing) = p.reopen_snapshot();
        p.reopen_current(pos, playing).unwrap();
        assert_eq!(audio.opened.lock().unwrap().last().unwrap(), "/music/b.mp3");
        assert_eq!(audio.position_ms(), 12_000);
        assert!(audio.playing.load(Ordering::SeqCst));
        assert_eq!(p.tick().status, PlaybackStatus::Playing);
    }

    #[test]
    fn resolver_maps_item_path_before_open() {
        let (mut p, audio) = player();
        p.set_resolver(Box::new(|item| {
            if let Some(key) = item.path.strip_prefix("remote:") {
                Ok(format!("/cache/{key}.m4a"))
            } else {
                Ok(item.path.clone())
            }
        }));
        p.set_queue(vec![
            item("a"),
            QueueItem {
                track: Track {
                    id: "r".into(),
                    title: "remote".into(),
                    artist: String::new(),
                    album: String::new(),
                    artwork_url: String::new(),
                    duration_ms: 0,
                },
                path: "remote:yt-1".into(),
            },
        ]);
        p.play_index(1).unwrap();
        assert_eq!(audio.opened.lock().unwrap()[0], "/cache/yt-1.m4a");
        // A device-swap reopen goes through the resolver too.
        let (pos, playing) = p.reopen_snapshot();
        p.reopen_current(pos, playing).unwrap();
        assert_eq!(
            audio.opened.lock().unwrap().last().unwrap(),
            "/cache/yt-1.m4a"
        );
    }

    #[test]
    fn resolver_error_aborts_play() {
        let (mut p, _) = player();
        p.set_resolver(Box::new(|_| Err("download failed".into())));
        p.set_queue(vec![item("a")]);
        assert!(p.play_index(0).is_err());
        assert_eq!(p.tick().status, PlaybackStatus::Stopped);
    }

    #[test]
    fn reopen_current_stays_paused() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a")]);
        p.play_index(0).unwrap();
        audio.pos.store(5_000, Ordering::SeqCst);
        p.control(Control::PlayPause).unwrap();
        let (pos, playing) = p.reopen_snapshot();
        p.reopen_current(pos, playing).unwrap();
        assert!(!audio.playing.load(Ordering::SeqCst));
        assert_eq!(audio.position_ms(), 5_000);
        assert_eq!(p.tick().status, PlaybackStatus::Paused);
    }

    #[test]
    fn reopen_current_noop_when_stopped() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("a")]);
        let (pos, playing) = p.reopen_snapshot();
        p.reopen_current(pos, playing).unwrap();
        assert!(audio.opened.lock().unwrap().is_empty());
    }

    #[test]
    fn remove_keeps_cursor_on_same_track() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(2).unwrap();
        p.remove(0).unwrap();
        assert_eq!(p.current_index(), Some(1));
        assert_eq!(p.queue()[1].path, "/music/c.mp3");
        assert!(p.remove(1).is_err(), "cannot drop the selected track");
        assert!(p.remove(9).is_err());
    }

    #[test]
    fn add_next_inserts_after_cursor_and_moves_duplicates() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(1).unwrap();
        // New path lands right after the cursor.
        p.add_next(item("x"));
        assert_eq!(p.queue()[2].path, "/music/x.mp3");
        assert_eq!(p.current_index(), Some(1));
        // A duplicate moves instead of duplicating, cursor follows.
        p.add_next(item("d"));
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/a.mp3",
                "/music/b.mp3",
                "/music/d.mp3",
                "/music/x.mp3",
                "/music/c.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(1));
        // The playing track itself is a no-op.
        p.add_next(item("b"));
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths.len(), 5);
    }

    #[test]
    fn play_next_outranks_shuffle() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(0).unwrap();
        p.set_shuffle(true);
        p.add_next(item("d"));
        // Even with shuffle on, the explicit next-up plays next. (add_next
        // moved "d" directly after the cursor, so it sits at index 1.)
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(1));
        assert_eq!(p.tick().track.unwrap().title, "d");
        // Consumed: the following advance is a shuffle pick, not "d" again.
        p.advance(1).unwrap();
        assert_ne!(p.current_index(), Some(1));
    }

    #[test]
    fn play_next_lined_up_in_order() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        p.play_index(0).unwrap();
        // Lining up b then c: each insert lands right after the cursor,
        // so c plays before b — priority order matches the visible queue.
        p.add_next(item("b"));
        p.add_next(item("c"));
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "c");
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "b");
    }

    #[test]
    fn play_next_stale_entries_are_dropped() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        p.play_index(0).unwrap();
        p.add_next(item("c"));
        // The lined-up track leaves the queue before its turn comes.
        p.remove(2).unwrap();
        p.advance(1).unwrap();
        // Stale entry dropped: ordinary advance to position 1.
        assert_eq!(p.current_index(), Some(1));
    }

    #[test]
    fn add_to_queue_end_drops_play_next_priority() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        p.play_index(0).unwrap();
        p.add_next(item("c"));
        // Changing your mind — send it to the end instead: no priority.
        p.add_end(item("c"));
        p.advance(1).unwrap();
        // Ordinary advance to position 1, not the end-sent "c" at index 2.
        assert_eq!(p.current_index(), Some(1));
    }

    #[test]
    fn replacement_queue_drops_old_priorities() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b")]);
        p.play_index(0).unwrap();
        p.add_next(item("b"));
        // A new playback context containing the same file must not
        // inherit the old line-up request.
        p.play_new_queue(vec![item("x"), item("y"), item("b")], 0)
            .unwrap();
        p.advance(1).unwrap();
        // Ordinary advance to "y" — a leaked request would jump to "b".
        assert_eq!(p.current_index(), Some(1));
    }

    #[test]
    fn relining_a_track_moves_its_request_not_duplicates() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(0).unwrap();
        p.add_next(item("b"));
        p.add_next(item("c"));
        p.add_next(item("b"));
        // B plays once, then c — the re-line moved b's request forward
        // instead of queueing a replay of b after c.
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "b");
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "c");
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "d");
    }

    #[test]
    fn promote_index_targets_the_clicked_copy() {
        let (mut p, _) = player();
        // The same file twice; the second copy is playing.
        p.set_queue(vec![item("x"), item("a"), item("x")]);
        p.play_index(2).unwrap();
        // Clicking Play next on the playing row must not move the other copy.
        p.promote_index(2, true).unwrap();
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, vec!["/music/x.mp3", "/music/a.mp3", "/music/x.mp3"]);
        assert_eq!(p.current_index(), Some(2));
    }

    #[test]
    fn promote_index_moves_rows_next_and_end() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(1).unwrap();
        // Row after the cursor lands immediately next.
        p.promote_index(3, true).unwrap();
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/a.mp3",
                "/music/b.mp3",
                "/music/d.mp3",
                "/music/c.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(1));
        // Row before the cursor: cursor follows the removal shift.
        p.promote_index(0, true).unwrap();
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/b.mp3",
                "/music/a.mp3",
                "/music/d.mp3",
                "/music/c.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(0));
        // End promotion puts the row last.
        p.promote_index(1, false).unwrap();
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/b.mp3",
                "/music/d.mp3",
                "/music/c.mp3",
                "/music/a.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(0));
        assert!(p.promote_index(9, true).is_err());
    }

    #[test]
    fn add_end_appends_and_moves_duplicates() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        p.play_index(0).unwrap();
        p.add_end(item("z"));
        assert_eq!(p.queue()[3].path, "/music/z.mp3");
        // Duplicate moves to the end, cursor follows.
        p.add_end(item("b"));
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/a.mp3",
                "/music/c.mp3",
                "/music/z.mp3",
                "/music/b.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(0));
        // Already-last and playing-track cases are no-ops.
        p.add_end(item("b"));
        p.add_end(item("a"));
        let paths: Vec<_> = p.queue().iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/music/a.mp3",
                "/music/c.mp3",
                "/music/z.mp3",
                "/music/b.mp3"
            ]
        );
    }

    #[test]
    fn move_item_shifts_middle_and_follows_cursor() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c"), item("d")]);
        p.play_index(1).unwrap();
        // Move a non-current item down across the cursor.
        p.move_item(0, 2).unwrap();
        assert_eq!(
            p.queue()
                .iter()
                .map(|i| i.path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "/music/b.mp3",
                "/music/c.mp3",
                "/music/a.mp3",
                "/music/d.mp3"
            ]
        );
        assert_eq!(p.current_index(), Some(0));
        // Move the current item itself to the end.
        p.move_item(0, 3).unwrap();
        assert_eq!(p.current_index(), Some(3));
        assert!(p.move_item(0, 9).is_err());
        p.move_item(3, 3).unwrap();
        assert_eq!(p.current_index(), Some(3));
    }

    #[test]
    fn crossfade_arms_in_fade_window_and_advances_without_reopen() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.set_crossfade_ms(5_000);
        p.play_index(0).unwrap();
        // 4s left of a 60s track: inside the 5s fade window.
        audio.pos.store(56_000, Ordering::SeqCst);
        p.tick();
        assert_eq!(
            audio.xfaded.lock().unwrap().as_ref().map(|x| x.0.as_str()),
            Some("/music/two.mp3")
        );
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Playing);
        assert_eq!(np.track.unwrap().title, "two");
        // The handoff already swapped the file in — no second `open`.
        assert_eq!(audio.opened.lock().unwrap().len(), 1);
    }

    #[test]
    fn crossfade_off_by_default_hard_cuts_on_finish() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        audio.pos.store(59_999, Ordering::SeqCst);
        p.tick();
        assert!(audio.xfaded.lock().unwrap().is_none());
        audio.finished.store(true, Ordering::SeqCst);
        p.tick();
        assert_eq!(audio.opened.lock().unwrap().len(), 2);
    }

    #[test]
    fn repeat_one_never_crossfades() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one")]);
        p.set_repeat(RepeatMode::One);
        p.set_crossfade_ms(5_000);
        p.play_index(0).unwrap();
        audio.pos.store(59_000, Ordering::SeqCst);
        p.tick();
        assert!(audio.xfaded.lock().unwrap().is_none());
    }

    #[test]
    fn removing_the_armed_track_cancels_its_fade() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two"), item("three")]);
        p.set_crossfade_ms(5_000);
        p.play_index(0).unwrap();
        audio.pos.store(56_000, Ordering::SeqCst);
        p.tick();
        assert!(audio.xfaded.lock().unwrap().is_some());
        // Drop the track that is fading in — its audio must stop too.
        p.remove(1).unwrap();
        assert!(audio.xfaded.lock().unwrap().is_none());
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        // Re-arming for the still-queued "three" is fine; the cursor
        // must land on it and "two" must never be opened.
        assert_eq!(np.track.unwrap().title, "three");
        assert!(!audio
            .opened
            .lock()
            .unwrap()
            .contains(&"/music/two.mp3".into()));
    }

    #[test]
    fn end_of_track_pauses_instead_of_advancing() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Paused);
        assert_eq!(np.track.unwrap().title, "one");
        assert!(p.take_end_pause_fired());
        assert!(!p.take_end_pause_fired());
    }

    #[test]
    fn end_of_track_does_not_refire_while_paused() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.finished.store(true, Ordering::SeqCst);
        p.tick();
        // The finished flag still reads true, but a paused player must not
        // advance or fire again on the next poll.
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Paused);
        assert_eq!(np.track.unwrap().title, "one");
    }

    #[test]
    fn end_of_track_beats_repeat_one() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one")]);
        p.set_repeat(RepeatMode::One);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Paused);
        assert!(p.take_end_pause_fired());
    }

    #[test]
    fn end_of_track_suppresses_crossfade_arm() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.set_crossfade_ms(5_000);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.pos.store(59_000, Ordering::SeqCst);
        p.tick();
        assert!(audio.xfaded.lock().unwrap().is_none());
    }

    #[test]
    fn end_of_track_survives_manual_skip() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        p.control(Control::Next).unwrap();
        audio.finished.store(true, Ordering::SeqCst);
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Paused);
        assert_eq!(np.track.unwrap().title, "two");
        assert!(p.take_end_pause_fired());
    }

    #[test]
    fn play_after_end_of_track_advances_normally() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.finished.store(true, Ordering::SeqCst);
        p.tick();
        p.control(Control::PlayPause).unwrap();
        let np = p.tick();
        assert_eq!(np.track.unwrap().title, "two");
        assert_eq!(np.status, PlaybackStatus::Playing);
    }

    #[test]
    fn arming_end_of_track_cancels_in_flight_crossfade() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.set_crossfade_ms(5_000);
        p.play_index(0).unwrap();
        audio.pos.store(59_000, Ordering::SeqCst);
        p.tick();
        assert!(audio.xfaded.lock().unwrap().is_some());
        p.set_pause_at_end(true);
        assert!(audio.xfaded.lock().unwrap().is_none());
    }

    #[test]
    fn end_of_track_fire_pauses_the_sink() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one")]);
        p.play_index(0).unwrap();
        p.set_pause_at_end(true);
        audio.finished.store(true, Ordering::SeqCst);
        p.tick();
        assert!(!audio.playing.load(Ordering::SeqCst));
    }

    #[test]
    fn play_new_queue_swaps_and_plays_on_success() {
        let (mut p, audio) = player();
        p.play_new_queue(vec![item("one"), item("two")], 1).unwrap();
        assert_eq!(audio.opened.lock().unwrap()[0], "/music/two.mp3");
        let np = p.tick();
        assert_eq!(np.status, PlaybackStatus::Playing);
        assert_eq!(np.track.unwrap().title, "two");
    }

    #[test]
    fn play_new_queue_failure_keeps_queue_and_playback() {
        let (mut p, audio) = player();
        p.set_queue(vec![item("one"), item("two")]);
        p.play_index(0).unwrap();
        audio.fail_open.store(true, Ordering::SeqCst);
        let result = p.play_new_queue(vec![item("three"), item("corrupt")], 1);
        assert!(result.is_err());
        let np = p.tick();
        // Nothing was discarded: the old queue still plays its first track.
        assert_eq!(np.status, PlaybackStatus::Playing);
        assert_eq!(np.track.unwrap().title, "one");
        assert_eq!(p.queue().len(), 2);
        assert_eq!(p.current_index(), Some(0));
    }

    #[test]
    fn play_new_queue_resumes_a_paused_crossfade_handoff() {
        let (mut p, audio) = player();
        // A crossfade into "two" is in flight while everything is paused.
        audio.crossfade_to("/music/two.mp3", 5_000).unwrap();
        audio.playing.store(false, Ordering::SeqCst);
        p.play_new_queue(vec![item("one"), item("two")], 1).unwrap();
        // Selecting the track is a play action even when the fade was paused.
        assert!(audio.playing.load(Ordering::SeqCst));
        assert_eq!(p.tick().track.unwrap().title, "two");
    }

    #[test]
    fn advance_skips_undecodable_tracks() {
        let (mut p, _audio) = player();
        p.set_queue(vec![
            item("one"),
            item("corrupt"),
            item("corrupt2"),
            item("four"),
        ]);
        p.play_index(0).unwrap();
        // Forward: both corrupt entries are skipped, landing on "four".
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(3));
        assert_eq!(p.tick().track.unwrap().title, "four");
        // Backward from "four" skips them in reverse too.
        p.advance(-1).unwrap();
        assert_eq!(p.current_index(), Some(0));
    }

    #[test]
    fn advance_past_pure_corruption_terminates() {
        let (mut p, _audio) = player();
        p.set_queue(vec![item("one"), item("corrupt"), item("corrupt2")]);
        p.play_index(0).unwrap();
        // Everything ahead is corrupt: bounded scan errors out instead
        // of looping.
        assert!(p.advance(1).is_err());
        // Repeat-all wraps around the corruption and lands back on the
        // one playable track rather than dying at the queue end.
        p.set_repeat(RepeatMode::All);
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(0));
    }

    #[test]
    fn corrupt_shuffle_pick_falls_back_to_scan() {
        let (mut p, _) = player();
        p.set_queue(vec![
            item("one"),
            item("corrupt"),
            item("corrupt2"),
            item("four"),
        ]);
        p.play_index(0).unwrap();
        p.set_shuffle(true);
        // Whatever the shuffle picks, the corrupt ones fail and the ring
        // scan lands on the one playable track.
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(3));
    }

    #[test]
    fn shuffle_scan_never_replays_current_without_repeat() {
        let (mut p, _) = player();
        p.set_queue(vec![item("one"), item("corrupt"), item("corrupt2")]);
        p.play_index(0).unwrap();
        p.set_shuffle(true);
        // Every alternative is corrupt: the ring scan must not reopen
        // the track that just finished — repeat-off means end of queue.
        assert!(p.advance(1).is_err());
    }

    #[test]
    fn next_on_unstarted_queue_plays_the_first_track() {
        let (mut p, _) = player();
        p.set_queue(vec![item("one"), item("two"), item("three")]);
        p.set_shuffle(true);
        // No current track: shuffle must not jump ahead of initialization.
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(0));
    }

    #[test]
    fn reverse_fed_play_next_preserves_album_order() {
        /* The queue_line_up command feeds multi-track play-next in
        reverse because add_next inserts behind the cursor; this locks
        the contract that pairing the two yields forward album order. */
        let mut p = LocalPlayer::new(std::sync::Arc::new(FakeAudio::new()));
        p.play_new_queue(vec![item("cur"), item("x")], 0).unwrap();
        for t in ["t3", "t2", "t1"] {
            p.add_next(item(t));
        }
        let pos: Vec<String> = (1..=3).map(|i| p.queue()[i].path.clone()).collect();
        assert_eq!(pos, vec!["/music/t1.mp3", "/music/t2.mp3", "/music/t3.mp3"]);
    }

    #[test]
    fn starting_queue_on_lined_up_track_consumes_request() {
        let (mut p, _) = player();
        p.set_queue(vec![item("a"), item("b"), item("c")]);
        // Line up "a" before anything plays: insert at front, already
        // first — then start the queue with Next.
        p.add_next(item("a"));
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(0));
        // Line up "c", let "a" finish: c plays, then ordinary order —
        // the consumed "a" must not replay from its stale request.
        p.add_next(item("c"));
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "c");
        p.advance(1).unwrap();
        assert_eq!(p.tick().track.unwrap().title, "b");
    }

    #[test]
    fn corrupt_armed_crossfade_falls_back_to_scan() {
        let (mut p, _) = player();
        p.set_queue(vec![item("one"), item("corrupt"), item("three")]);
        p.play_index(0).unwrap();
        // The fade-in was armed while the file still looked fine; by the
        // natural end it no longer decodes. Advance must skip past it.
        p.xfade_armed = Some(1);
        p.advance(1).unwrap();
        assert_eq!(p.current_index(), Some(2));
        assert_eq!(p.tick().track.unwrap().title, "three");
    }

    #[test]
    fn play_new_queue_failure_keeps_crossfade_armed() {
        let (mut p, audio) = player();
        audio.crossfade_to("/music/two.mp3", 5_000).unwrap();
        audio.fail_open.store(true, Ordering::SeqCst);
        // The corrupt selection matches nothing in the fade and fails to decode.
        let result = p.play_new_queue(vec![item("corrupt")], 0);
        assert!(result.is_err());
        // The in-flight fade was never touched.
        assert!(audio.xfaded.lock().unwrap().is_some());
    }
}
