//! rodio-backed `AudioOut` for the local player. One OS output stream;
//! `open` replaces the main channel's contents so `get_pos` stays correct.
//! `crossfade_to` runs the next track on a second channel of the same
//! mixer and fades the two volumes across `fade_ms`.

use noctbeat_core::eq::{EqBank, EqState};
use noctbeat_core::fx::{FxBank, FxState};
use noctbeat_core::player::AudioOut;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{Decoder, Sample, Source};
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Source-time clock for one wrapped decoder. Rodio applies playback speed
/// outside this source, so counting consumed source frames stays exact across
/// dynamic rate changes and avoids rodio's span-dependent position bookkeeping.
#[derive(Default)]
struct SourcePosition {
    nanos: AtomicU64,
}

impl SourcePosition {
    fn add_nanos(&self, nanos: u64) {
        if nanos != 0 {
            self.nanos.fetch_add(nanos, Ordering::Relaxed);
        }
    }

    fn reset(&self, pos: Duration) {
        self.nanos.store(
            pos.as_nanos().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    fn position_ms(&self) -> u64 {
        self.nanos.load(Ordering::Relaxed) / 1_000_000
    }
}

struct Inner {
    _sink: rodio::MixerDeviceSink,
    mixer: rodio::mixer::Mixer,
    player: rodio::Player,
    position: Arc<SourcePosition>,
    /// Second channel fading the next track in during a crossfade.
    b_player: Option<rodio::Player>,
    b_position: Option<Arc<SourcePosition>>,
}

/// Cancellation token for an in-flight crossfade; the ramp thread
/// polls it between volume steps.
struct Fade {
    cancel: Arc<AtomicBool>,
}

/// `Source` wrapper that applies the shared EQ bank to every sample.
struct EqSource<I> {
    inner: I,
    state: Arc<EqState>,
    bank: EqBank,
    /// Interleaved channel cursor, cycles 0..channels-1 per sample.
    channel: usize,
}

/// `Source` wrapper that applies the shared FX bank (reverb/8D/echo) to
/// every sample; rebuilt when the mode changes or on seek.
struct FxSource<I> {
    inner: I,
    state: Arc<FxState>,
    bank: FxBank,
    /// Interleaved channel cursor, cycles 0..channels-1 per sample.
    channel: usize,
}

impl<I> FxSource<I>
where
    I: Source<Item = Sample>,
{
    fn wrap(inner: I, state: Arc<FxState>) -> Self {
        let bank = FxBank::new(
            inner.channels().get() as usize,
            inner.sample_rate().get(),
            state.mode(),
        );
        Self {
            inner,
            state,
            bank,
            channel: 0,
        }
    }
}

impl<I> Iterator for FxSource<I>
where
    I: Source<Item = Sample>,
{
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Sample> {
        let x = self.inner.next()?;
        let mode = self.state.mode();
        if mode != self.bank.mode() {
            // Mode switched mid-stream: drop stale delay-line tails.
            self.bank.reset(mode);
        }
        let ch = self.channel;
        self.channel = (self.channel + 1) % (self.inner.channels().get() as usize).max(1);
        Some(self.bank.process(ch, x, &self.state))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<I> Source for FxSource<I>
where
    I: Source<Item = Sample>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let r = self.inner.try_seek(pos);
        if r.is_ok() {
            // Drop delay-line memory so the seek doesn't ring stale tails.
            self.bank.reset(self.state.mode());
            self.channel = 0;
        }
        r
    }
}

impl<I> EqSource<I>
where
    I: Source<Item = Sample>,
{
    fn wrap(inner: I, state: Arc<EqState>) -> Self {
        let bank = EqBank::new(
            inner.channels().get() as usize,
            inner.sample_rate().get() as f32,
        );
        Self {
            inner,
            state,
            bank,
            channel: 0,
        }
    }
}

impl<I> Iterator for EqSource<I>
where
    I: Source<Item = Sample>,
{
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Sample> {
        let x = self.inner.next()?;
        self.bank.sync(&self.state);
        let ch = self.channel;
        self.channel = (self.channel + 1) % (self.inner.channels().get() as usize).max(1);
        Some(self.bank.process(ch, x))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<I> Source for EqSource<I>
where
    I: Source<Item = Sample>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let r = self.inner.try_seek(pos);
        if r.is_ok() {
            // Drop filter memory so the seek doesn't click with stale state.
            self.bank = EqBank::new(
                self.inner.channels().get() as usize,
                self.inner.sample_rate().get() as f32,
            );
            self.channel = 0;
        }
        r
    }
}

/// Mono PCM tap shared with the analysis poller: `next` appends, the
/// poller drains — the real spectrum source for the visualizer.
pub struct Tap {
    pub mono: Mutex<Vec<f32>>,
    /// Sample rate of the last wrapped source (0 before any open).
    pub rate: std::sync::atomic::AtomicU32,
    /// Live sources feeding this tap. Crossfades briefly have two sources;
    /// batching is disabled then so overlapping tracks keep the pre-batch
    /// per-frame behavior instead of becoming artificial consecutive blocks.
    pub active_sources: AtomicUsize,
}

/// `Source` wrapper that copies a mono downmix of passing samples into
/// the shared tap; playback samples are untouched.
struct TapSource<I> {
    inner: I,
    tap: Arc<Tap>,
    position: Arc<SourcePosition>,
    sample_rate: u32,
    /// Running sum for the frame being downmixed.
    acc: f32,
    ch: usize,
    /// Mono frames waiting for one shared-lock batch append.
    pending: Vec<f32>,
    /// Complete source frames not yet added to the shared clock.
    unflushed_frames: u32,
    /// Fractional frame duration carried between batches, in the numerator
    /// units of `frames * 1e9 / sample_rate`.
    position_remainder: u64,
}

const TAP_BATCH_FRAMES: usize = 512;
const POSITION_BATCH_FRAMES: u32 = 64;
const TAP_BACKLOG_MONO_SAMPLES: usize = 96_000;

impl<I> TapSource<I>
where
    I: Source<Item = Sample>,
{
    fn wrap(inner: I, tap: Arc<Tap>, position: Arc<SourcePosition>) -> Self {
        tap.active_sources.fetch_add(1, Ordering::Relaxed);
        let sample_rate = inner.sample_rate().get();
        tap.rate
            .store(sample_rate, std::sync::atomic::Ordering::Relaxed);
        Self {
            inner,
            tap,
            position,
            sample_rate,
            acc: 0.0,
            ch: 0,
            pending: Vec::with_capacity(TAP_BATCH_FRAMES),
            unflushed_frames: 0,
            position_remainder: 0,
        }
    }
}

impl<I> TapSource<I> {
    fn flush_analysis(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if let Ok(mut shared) = self.tap.mono.lock() {
            // Bound the backlog at ~2 s at 48 kHz. Batch appends can cross
            // the cap, so clear before extending rather than letting the
            // backlog grow by a full batch at a time.
            if shared.len() + self.pending.len() > TAP_BACKLOG_MONO_SAMPLES {
                shared.clear();
            }
            shared.extend_from_slice(&self.pending);
        }
        self.pending.clear();
    }

    fn flush_position(&mut self) {
        if self.unflushed_frames == 0 || self.sample_rate == 0 {
            return;
        }
        let rate = self.sample_rate as u128;
        let total = self.unflushed_frames as u128 * 1_000_000_000 + self.position_remainder as u128;
        self.position.add_nanos((total / rate) as u64);
        self.position_remainder = (total % rate) as u64;
        self.unflushed_frames = 0;
    }

    fn flush_all(&mut self) {
        self.flush_position();
        self.flush_analysis();
    }

    fn note_frame(&mut self, sample_rate: u32) {
        if sample_rate != self.sample_rate {
            self.flush_position();
            self.position_remainder = 0;
            self.sample_rate = sample_rate;
        }
        self.unflushed_frames += 1;
        if self.unflushed_frames >= POSITION_BATCH_FRAMES {
            self.flush_position();
        }
    }

    fn push_shared(&mut self, mono: f32) {
        if let Ok(mut shared) = self.tap.mono.lock() {
            if shared.len() >= TAP_BACKLOG_MONO_SAMPLES {
                shared.clear();
            }
            shared.push(mono);
        }
    }
}

impl<I> Drop for TapSource<I> {
    fn drop(&mut self) {
        self.flush_all();
        self.tap.active_sources.fetch_sub(1, Ordering::Relaxed);
    }
}

impl<I> Iterator for TapSource<I>
where
    I: Source<Item = Sample>,
{
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Sample> {
        let Some(x) = self.inner.next() else {
            self.flush_all();
            return None;
        };
        self.acc += x;
        self.ch += 1;
        if self.ch >= self.inner.channels().get() as usize {
            let mono = self.acc / self.ch as f32;
            self.acc = 0.0;
            self.ch = 0;
            self.note_frame(self.inner.sample_rate().get());
            if self.tap.active_sources.load(Ordering::Relaxed) == 1 {
                self.pending.push(mono);
                if self.pending.len() >= TAP_BATCH_FRAMES {
                    self.flush_analysis();
                }
            } else {
                // A crossfade means another source is concurrently feeding
                // this tap. Keep the old per-frame behavior here: alternating
                // 512-frame blocks would invent strong boundary frequencies
                // that the beat detector cannot distinguish from audio.
                self.flush_analysis();
                self.push_shared(mono);
            }
        }
        Some(x)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<I> Source for TapSource<I>
where
    I: Source<Item = Sample>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        // Samples already consumed belong before the seek in analysis order,
        // and a failed seek must not lose their position contribution.
        self.flush_all();
        let result = self.inner.try_seek(pos);
        if result.is_ok() {
            self.position.reset(pos);
            self.position_remainder = 0;
        }
        result
    }
}

pub struct RodioOut {
    inner: Arc<Mutex<Option<Inner>>>,
    /// Live EQ gains shared with every wrapped source.
    eq: Arc<EqState>,
    /// Shared analysis tap for the beat/spectrum poller.
    tap: Arc<Tap>,
    /// Live FX mode shared with every wrapped source.
    fx: Arc<FxState>,
    /// User volume (f32 bits) — the ramp thread targets this so a volume
    /// change mid-fade still lands on the latest value.
    base_volume: Arc<AtomicU32>,
    /// Playback speed (f32 bits) — restored onto every replacement channel
    /// (crossfade B, post-`set_device` player) and used to scale the analysis
    /// tap's cadence.
    speed: Arc<AtomicU32>,
    /// Live crossfade job, if any.
    fade: Mutex<Option<Fade>>,
    /// (path, duration) the second channel is fading in; consumed by
    /// `take_crossfaded` when the player cursor catches up.
    armed: Mutex<Option<(String, Option<u64>)>>,
}

fn device_name(d: &rodio::cpal::Device) -> String {
    d.description()
        .map(|x| x.name().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

impl RodioOut {
    fn open_sink(name: Option<&str>) -> Option<rodio::MixerDeviceSink> {
        match name {
            None => rodio::DeviceSinkBuilder::open_default_sink().ok(),
            Some(n) => {
                let dev = rodio::cpal::default_host()
                    .output_devices()
                    .ok()?
                    .find(|d| device_name(d) == n)?;
                rodio::DeviceSinkBuilder::from_device(dev)
                    .and_then(|b| b.open_stream())
                    .ok()
            }
        }
    }

    /// Names of the OS output devices (speakers, headphones, Bluetooth
    /// sinks) for the settings picker.
    pub fn list_outputs() -> Vec<String> {
        rodio::cpal::default_host()
            .output_devices()
            .map(|it| it.map(|d| device_name(&d)).collect())
            .unwrap_or_default()
    }

    /// Try to open the OS default output device. Returns None when no device
    /// exists (CI, headless) — callers fall back to NullAudio.
    pub fn open_default() -> Option<Self> {
        Self::open_named(None)
    }

    /// Open the output device named `name` (None = OS default).
    pub fn open_named(name: Option<&str>) -> Option<Self> {
        let sink = Self::open_sink(name)?;
        let player = rodio::Player::connect_new(sink.mixer());
        Some(Self {
            inner: Arc::new(Mutex::new(Some(Inner {
                mixer: sink.mixer().clone(),
                _sink: sink,
                player,
                position: Arc::new(SourcePosition::default()),
                b_player: None,
                b_position: None,
            }))),
            eq: Arc::new(EqState::new()),
            tap: Arc::new(Tap {
                mono: Mutex::new(Vec::new()),
                rate: std::sync::atomic::AtomicU32::new(0),
                active_sources: AtomicUsize::new(0),
            }),
            fx: Arc::new(FxState::new()),
            base_volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            speed: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            fade: Mutex::new(None),
            armed: Mutex::new(None),
        })
    }

    /// Cancel an in-flight crossfade: the ramp thread restores the main
    /// channel's volume and the second channel is dropped.
    fn disarm(&self) {
        if let Ok(mut f) = self.fade.lock() {
            if let Some(fade) = f.take() {
                fade.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Ok(mut a) = self.armed.lock() {
            *a = None;
        }
        if let Ok(mut g) = self.inner.lock() {
            if let Some(inner) = g.as_mut() {
                inner.b_player = None;
                inner.b_position = None;
                inner
                    .player
                    .set_volume(f32::from_bits(self.base_volume.load(Ordering::Relaxed)));
            }
        }
    }

    /// Shared EQ handle — `set` retunes every source live.
    pub fn eq(&self) -> Arc<EqState> {
        self.eq.clone()
    }

    /// Shared FX handle — `set` switches the live effect mode.
    pub fn fx(&self) -> Arc<FxState> {
        self.fx.clone()
    }

    /// Analysis tap: drains mono samples and reports the current rate so
    /// the poller can rebuild its detector when the rate changes. The rate
    /// is scaled by playback speed: at 1.25× the sink consumes 25% more
    /// samples per second, so reporting `rate × speed` keeps the detector's
    /// clock (and Goertzel bins) in audible time/frequency.
    pub fn tap_take(&self) -> (Vec<f32>, u32) {
        let buf = self
            .tap
            .mono
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default();
        let rate = self.tap.rate.load(std::sync::atomic::Ordering::Relaxed);
        let speed = f32::from_bits(self.speed.load(Ordering::Relaxed));
        ((buf), ((rate as f32) * speed).round() as u32)
    }

    /// Re-point playback at the device `name` (None = OS default). The
    /// previous stream is dropped, so the caller must re-open the current
    /// track to resume it.
    pub fn set_device(&self, name: Option<&str>) -> Result<(), String> {
        self.disarm();
        let sink = Self::open_sink(name).ok_or("audio device unavailable")?;
        let player = rodio::Player::connect_new(sink.mixer());
        player.set_speed(f32::from_bits(self.speed.load(Ordering::Relaxed)));
        *self.inner.lock().map_err(|e| e.to_string())? = Some(Inner {
            mixer: sink.mixer().clone(),
            _sink: sink,
            player,
            position: Arc::new(SourcePosition::default()),
            b_player: None,
            b_position: None,
        });
        Ok(())
    }
}

impl AudioOut for RodioOut {
    fn open(&self, path: &str) -> Result<Option<u64>, String> {
        // Decode before disarming: a corrupt or missing file must leave
        // an in-flight crossfade untouched, so atomic queue replacement
        // (`play_new_queue`) genuinely disturbs nothing on failure.
        let file = File::open(path).map_err(|e| format!("open {path}: {e}"))?;
        let decoder = Decoder::try_from(file).map_err(|e| e.to_string())?;
        let dur = decoder.total_duration().map(|d| d.as_millis() as u64);
        self.disarm();
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        let inner = guard.as_mut().ok_or("no audio device")?;
        inner.player.clear();
        // A fade may have left the main channel turned down — restore it.
        inner
            .player
            .set_volume(f32::from_bits(self.base_volume.load(Ordering::Relaxed)));
        let position = Arc::new(SourcePosition::default());
        inner.player.append(TapSource::wrap(
            EqSource::wrap(FxSource::wrap(decoder, self.fx.clone()), self.eq.clone()),
            self.tap.clone(),
            position.clone(),
        ));
        inner.position = position;
        Ok(dur)
    }
    fn play(&self) {
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                i.player.play();
                if let Some(b) = i.b_player.as_ref() {
                    b.play();
                }
            }
        }
    }
    fn pause(&self) {
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                i.player.pause();
                if let Some(b) = i.b_player.as_ref() {
                    b.pause();
                }
            }
        }
    }
    fn position_ms(&self) -> u64 {
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                return i.position.position_ms();
            }
        }
        0
    }
    fn seek(&self, position_ms: u64) -> Result<(), String> {
        // Seeking back kills a pending fade — the track is staying.
        self.disarm();
        let guard = self.inner.lock().map_err(|e| e.to_string())?;
        let inner = guard.as_ref().ok_or("no audio device")?;
        // rodio's speed filter multiplies the seek target by the factor,
        // so pass source position ÷ speed to land on `position_ms`.
        let speed = inner.player.speed() as f64;
        let player_pos = Duration::from_secs_f64(position_ms as f64 / 1000.0 / speed);
        inner.player.try_seek(player_pos).map_err(|e| e.to_string())
    }
    fn set_volume(&self, volume: f32) {
        self.base_volume.store(volume.to_bits(), Ordering::Relaxed);
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                i.player.set_volume(volume);
            }
        }
    }
    fn set_speed(&self, speed: f32) {
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                i.player.set_speed(speed);
                if let Some(b) = i.b_player.as_ref() {
                    b.set_speed(speed);
                }
            }
        }
    }
    fn is_finished(&self) -> bool {
        if let Ok(g) = self.inner.lock() {
            if let Some(i) = g.as_ref() {
                return i.player.empty();
            }
        }
        false
    }

    /// Start `path` on a second mixer channel at volume 0 and spawn the
    /// ramp: main channel fades base→0 while the new one fades 0→base,
    /// then the old channel is cleared (which is what `is_finished`
    /// reports, driving the queue advance).
    fn crossfade_to(&self, path: &str, fade_ms: u64) -> Result<Option<u64>, String> {
        if fade_ms == 0 {
            return Err("crossfade disabled".into());
        }
        let file = File::open(path).map_err(|e| format!("open {path}: {e}"))?;
        let decoder = Decoder::try_from(file).map_err(|e| e.to_string())?;
        let dur = decoder.total_duration().map(|d| d.as_millis() as u64);
        // Never fade longer than the incoming track — otherwise a short
        // interlude would finish under the outgoing one and be skipped.
        let fade_ms = dur.map_or(fade_ms, |d| fade_ms.min(d).max(1));
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        let inner = guard.as_mut().ok_or("no audio device")?;
        // Replace any earlier armed fade.
        if let Ok(mut f) = self.fade.lock() {
            if let Some(prev) = f.take() {
                prev.cancel.store(true, Ordering::Relaxed);
            }
        }
        inner.b_player = None;
        inner.b_position = None;
        let b = rodio::Player::connect_new(&inner.mixer);
        b.set_speed(f32::from_bits(self.speed.load(Ordering::Relaxed)));
        let b_position = Arc::new(SourcePosition::default());
        b.append(TapSource::wrap(
            EqSource::wrap(FxSource::wrap(decoder, self.fx.clone()), self.eq.clone()),
            self.tap.clone(),
            b_position.clone(),
        ));
        b.set_volume(0.0);
        b.play();
        inner.b_player = Some(b);
        inner.b_position = Some(b_position);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.fade.lock().map_err(|e| e.to_string())? = Some(Fade {
            cancel: cancel.clone(),
        });
        *self.armed.lock().map_err(|e| e.to_string())? = Some((path.to_string(), dur));
        let base_volume = self.base_volume.clone();
        let inner2 = self.inner.clone();
        std::thread::spawn(move || {
            let steps = 30u32;
            let step = Duration::from_millis((fade_ms / steps as u64).max(10));
            let mut i = 0u32;
            while i < steps {
                {
                    let Ok(mut g) = inner2.lock() else { return };
                    let Some(inner) = g.as_mut() else { return };
                    let base = f32::from_bits(base_volume.load(Ordering::Relaxed));
                    if cancel.load(Ordering::Relaxed) {
                        // Cancel path: whichever channel is in `player`
                        // (a swap may already have put B there) goes to
                        // full volume and the extra channel is dropped.
                        inner.player.set_volume(base);
                        inner.b_player = None;
                        inner.b_position = None;
                        return;
                    }
                    if !inner.player.is_paused() {
                        // Freeze the ramp while paused — otherwise the
                        // fade would complete and cut the paused track.
                        i += 1;
                        let t = i as f32 / steps as f32;
                        inner.player.set_volume(base * (1.0 - t));
                        if let Some(b) = inner.b_player.as_ref() {
                            b.set_volume(base * t);
                        }
                    }
                }
                std::thread::sleep(step);
            }
            // Fade finished: empty the old channel so `is_finished`
            // drives the queue advance; `take_crossfaded` swaps B in.
            if !cancel.load(Ordering::Relaxed) {
                if let Ok(mut g) = inner2.lock() {
                    if let Some(inner) = g.as_mut() {
                        inner.player.clear();
                    }
                }
            }
        });
        Ok(dur)
    }

    /// When `path` is the track the second channel is fading in, make it
    /// the live channel (the fading-out player is dropped) and report
    /// its duration. The player's `open` is then skipped.
    fn take_crossfaded(&self, path: &str) -> Option<u64> {
        let armed = self.armed.lock().ok()?.clone()?;
        if armed.0 != path {
            return None;
        }
        *self.armed.lock().ok()? = None;
        // Stop the ramp first — on cancel the thread normalizes whatever
        // sits in `player` to full volume and clears `b_player`.
        if let Ok(mut f) = self.fade.lock() {
            if let Some(fade) = f.take() {
                fade.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Ok(mut g) = self.inner.lock() {
            if let Some(inner) = g.as_mut() {
                if let Some(b) = inner.b_player.take() {
                    if b.empty() {
                        // The incoming track already ran its full length
                        // under the fade (shorter than the window) — let
                        // the caller open it fresh instead of swapping
                        // in an exhausted channel.
                        inner.b_position = None;
                        return None;
                    }
                    let position = inner.b_position.take().unwrap_or_default();
                    let _old = std::mem::replace(&mut inner.player, b);
                    inner.position = position;
                }
            }
        }
        Some(armed.1.unwrap_or(0))
    }

    /// Abort a pending fade (queue mutation, explicit stop): the ramp
    /// restores the main channel and the fading-in one is dropped.
    fn cancel_crossfade(&self) {
        self.disarm();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FiniteSource {
        remaining: usize,
        channels: u16,
    }

    impl FiniteSource {
        fn stereo(samples: usize) -> Self {
            Self {
                remaining: samples,
                channels: 2,
            }
        }
    }

    impl Iterator for FiniteSource {
        type Item = Sample;

        fn next(&mut self) -> Option<Sample> {
            if self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            Some(1.0)
        }
    }

    impl Source for FiniteSource {
        fn current_span_len(&self) -> Option<usize> {
            Some(self.remaining)
        }

        fn channels(&self) -> rodio::ChannelCount {
            rodio::ChannelCount::new(self.channels).unwrap()
        }

        fn sample_rate(&self) -> rodio::SampleRate {
            rodio::SampleRate::new(48_000).unwrap()
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }

        fn try_seek(&mut self, _pos: Duration) -> Result<(), rodio::source::SeekError> {
            Ok(())
        }
    }

    fn test_tap() -> Arc<Tap> {
        Arc::new(Tap {
            mono: Mutex::new(Vec::new()),
            rate: std::sync::atomic::AtomicU32::new(0),
            active_sources: AtomicUsize::new(0),
        })
    }

    #[test]
    fn source_position_counts_complete_frames_in_source_time() {
        let tap = test_tap();
        let position = Arc::new(SourcePosition::default());
        let source = TapSource::wrap(FiniteSource::stereo(1_536), tap, position.clone());
        let mut sped = source.speed(1.0);
        for _ in 0..768 {
            assert!(sped.next().is_some());
        }

        // 768 interleaved stereo samples are 384 frames = 8 ms at 48 kHz.
        assert_eq!(position.position_ms(), 8);

        // A dynamic rate change outside the source must not rescale frames
        // that pass after it: another 384 source frames are still 8 ms.
        sped.set_factor(2.0);
        for _ in 0..768 {
            assert!(sped.next().is_some());
        }
        assert_eq!(position.position_ms(), 16);
    }

    #[test]
    fn source_position_seek_receives_unscaled_source_time() {
        let tap = test_tap();
        let position = Arc::new(SourcePosition::default());
        let source = TapSource::wrap(FiniteSource::stereo(768), tap, position.clone());
        let mut sped = source.speed(2.0);
        sped.try_seek(Duration::from_secs(30)).unwrap();

        // The speed wrapper multiplies seek positions before forwarding, so
        // the inner clock must keep the resulting source-time target.
        assert_eq!(position.position_ms(), 60_000);
    }

    #[test]
    fn tap_batches_without_losing_mono_frames() {
        let tap = test_tap();
        {
            let mut source = TapSource::wrap(
                FiniteSource::stereo(1_200),
                tap.clone(),
                Arc::new(SourcePosition::default()),
            );
            for _ in 0..1_200 {
                assert_eq!(source.next(), Some(1.0));
            }
            assert_eq!(source.next(), None);
        }

        let mono = tap.mono.lock().unwrap();
        assert_eq!(mono.len(), 600);
        assert!(mono.iter().all(|sample| *sample == 1.0));
    }

    #[test]
    fn tap_flushes_partial_batch_on_drop() {
        let tap = test_tap();
        {
            let mut source = TapSource::wrap(
                FiniteSource::stereo(20),
                tap.clone(),
                Arc::new(SourcePosition::default()),
            );
            for _ in 0..20 {
                assert!(source.next().is_some());
            }
        }

        assert_eq!(tap.mono.lock().unwrap().len(), 10);
    }

    #[test]
    fn overlapping_sources_keep_unbatched_crossfade_behavior() {
        let tap = test_tap();
        let mut first = TapSource::wrap(
            FiniteSource::stereo(1_024),
            tap.clone(),
            Arc::new(SourcePosition::default()),
        );
        for _ in 0..10 {
            assert!(first.next().is_some());
        }
        assert_eq!(tap.mono.lock().unwrap().len(), 0);

        let second = TapSource::wrap(
            FiniteSource::stereo(1_024),
            tap.clone(),
            Arc::new(SourcePosition::default()),
        );
        assert_eq!(tap.active_sources.load(Ordering::Relaxed), 2);
        assert!(first.next().is_some());
        assert!(first.next().is_some());
        assert_eq!(tap.mono.lock().unwrap().len(), 6);

        drop(first);
        drop(second);
        assert_eq!(tap.active_sources.load(Ordering::Relaxed), 0);
    }
}
