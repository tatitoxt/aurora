//! Beat/energy analysis on raw PCM fed by whatever loopback capture is active.
//! Pure DSP, no I/O: silence -> rest, onsets -> `beat`, BPM from onset intervals.

use serde::Serialize;

const WINDOW: usize = 1024; // ~21ms at 48k
const ONSET_HISTORY: usize = 43; // ~0.9s window for adaptive threshold
const SMOOTH_ATTACK: f32 = 0.45;
const SMOOTH_RELEASE: f32 = 0.08;
const MAX_BPM_SAMPLES: usize = 8;
/// Number of visualizer spectrum bands.
pub const BANDS: usize = 16;

/// 16 log-spaced analysis frequencies, ~40 Hz to ~16 kHz.
fn band_freqs() -> [f32; BANDS] {
    let lo = 40f32.ln();
    let hi = 16_000f32.ln();
    std::array::from_fn(|i| (lo + (hi - lo) * i as f32 / (BANDS - 1) as f32).exp())
}

fn band_coeffs(sample_rate: u32) -> [(f32, f32); BANDS] {
    band_freqs().map(|freq| {
        let w = 2.0 * std::f32::consts::PI * freq / sample_rate as f32;
        (freq, 2.0 * w.cos())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnergyUpdate {
    /// Smoothed loudness 0..1.
    pub level: f32,
    /// True on a detected onset frame.
    pub beat: bool,
    /// Rolling tempo estimate when enough onsets have been seen.
    pub bpm: Option<f32>,
    /// Smoothed per-band amplitude 0..1 for the visualizer.
    pub bands: [f32; BANDS],
}

/// Windowed-RMS + energy-flux onset detector with adaptive threshold.
pub struct BeatDetector {
    sample_rate: u32,
    buf: Vec<f32>,
    /// Recent short-window energies for the adaptive threshold.
    flux_hist: [f32; ONSET_HISTORY],
    flux_i: usize,
    prev_energy: f32,
    level: f32,
    band_state: [f32; BANDS],
    /// (frequency, Goertzel coefficient), fixed while the source rate is fixed.
    band_coeffs: [(f32, f32); BANDS],
    onset_times_ms: Vec<u64>,
    cursor_ms: u64,
    /// Fractional millisecond remainder: sample-rate clock arithmetic must
    /// not truncate every 1024-frame window independently (at 44.1 kHz that
    /// loses ~1% of elapsed time and skews BPM/refractory timing).
    cursor_rem_ms: u64,
    last_beat_ms: Option<u64>,
    refractory_ms: u64,
}

impl BeatDetector {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            buf: Vec::with_capacity(WINDOW),
            flux_hist: [0.0; ONSET_HISTORY],
            flux_i: 0,
            prev_energy: 0.0,
            level: 0.0,
            band_state: [0.0; BANDS],
            band_coeffs: band_coeffs(sample_rate),
            onset_times_ms: Vec::with_capacity(MAX_BPM_SAMPLES),
            cursor_ms: 0,
            cursor_rem_ms: 0,
            last_beat_ms: None,
            refractory_ms: 160,
        }
    }

    /// Rate the detector was built for — rebuild when the source rate changes.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Feed mono samples normalized to [-1, 1], including visualizer spectrum.
    pub fn push(&mut self, samples: &[f32]) -> EnergyUpdate {
        self.push_with_spectrum(samples, true)
    }

    /// Feed mono samples. Loudness/beat analysis always runs because the tray
    /// consumes it; the 16 Goertzel band filters only run while the spectrum
    /// visualizer is visible. With spectrum off, existing bands decay toward
    /// zero so pause/idle settling cannot be pinned by stale visual state.
    pub fn push_with_spectrum(&mut self, samples: &[f32], analyze_spectrum: bool) -> EnergyUpdate {
        // Aggregate over all complete windows in this push: level/bpm from the
        // latest window, `beat` if any window had an onset (beats must not be
        // lost when a push spans several windows).
        let mut beat = false;
        for &s in samples {
            self.buf.push(s);
            if self.buf.len() == WINDOW {
                if self.process_window_with_spectrum(analyze_spectrum).beat {
                    beat = true;
                }
                self.buf.clear();
            }
        }
        EnergyUpdate {
            level: self.level.clamp(0.0, 1.0),
            beat,
            bpm: self.bpm(),
            bands: self.band_state,
        }
    }

    /// Analyze the current window in one pass: RMS plus every Goertzel band.
    /// Keeping the band states in arrays lets the inner loop vectorize across
    /// independent bands instead of rereading the whole window 16 times.
    fn analyze_window(&self, analyze_spectrum: bool) -> (f32, [f32; BANDS]) {
        let n = self.buf.len();
        let mut sumsq = 0.0f32;
        let mut s1 = [0.0f32; BANDS];
        let mut s2 = [0.0f32; BANDS];
        for &x in &self.buf {
            sumsq += x * x;
            if analyze_spectrum {
                for i in 0..BANDS {
                    let coeff = self.band_coeffs[i].1;
                    let s0 = x + coeff * s1[i] - s2[i];
                    s2[i] = s1[i];
                    s1[i] = s0;
                }
            }
        }
        let scale = n.max(1) as f32;
        let bands = if analyze_spectrum {
            std::array::from_fn(|i| {
                let coeff = self.band_coeffs[i].1;
                let mag = (s1[i] * s1[i] + s2[i] * s2[i] - coeff * s1[i] * s2[i]).sqrt();
                2.0 * mag / scale
            })
        } else {
            [0.0; BANDS]
        };
        ((sumsq / scale).sqrt(), bands)
    }

    fn process_window_with_spectrum(&mut self, analyze_spectrum: bool) -> EnergyUpdate {
        let (energy, band_amps) = self.analyze_window(analyze_spectrum);
        let elapsed = WINDOW as u64 * 1000 + self.cursor_rem_ms;
        self.cursor_ms += elapsed / self.sample_rate as u64;
        self.cursor_rem_ms = elapsed % self.sample_rate as u64;

        // Smoothed level: fast attack, slow release.
        let k = if energy > self.level {
            SMOOTH_ATTACK
        } else {
            SMOOTH_RELEASE
        };
        self.level += (energy - self.level) * k;

        // Onset: positive flux vs. adaptive mean of recent flux.
        let flux = (energy - self.prev_energy).max(0.0);
        self.prev_energy = energy;
        let mean: f32 = self.flux_hist.iter().sum::<f32>() / ONSET_HISTORY as f32;
        self.flux_hist[self.flux_i] = flux;
        self.flux_i = (self.flux_i + 1) % ONSET_HISTORY;

        let threshold = mean * 1.7 + 0.01;
        let mut beat = false;
        let since_last_beat = self
            .last_beat_ms
            .map(|last| self.cursor_ms.saturating_sub(last))
            .unwrap_or(u64::MAX);
        if flux > threshold && energy > 0.02 && since_last_beat > self.refractory_ms {
            beat = true;
            self.last_beat_ms = Some(self.cursor_ms);
            self.onset_times_ms.push(self.cursor_ms);
            if self.onset_times_ms.len() > MAX_BPM_SAMPLES {
                self.onset_times_ms.remove(0);
            }
        }

        // Spectrum: per-band amplitude with the same attack/release as
        // the level so bars rise fast and fall smoothly.
        let nyquist = self.sample_rate as f32 / 2.0;
        for (i, &(f, _)) in self.band_coeffs.iter().enumerate() {
            // Above Nyquist the Goertzel aliases lower frequencies into the
            // band — report silence instead of fake high-band energy.
            let amp = if f < nyquist {
                band_amps[i].sqrt().min(1.0)
            } else {
                0.0
            };
            let k = if amp > self.band_state[i] {
                SMOOTH_ATTACK
            } else {
                SMOOTH_RELEASE
            };
            self.band_state[i] += (amp - self.band_state[i]) * k;
        }

        EnergyUpdate {
            level: self.level.clamp(0.0, 1.0),
            beat,
            bpm: self.bpm(),
            bands: self.band_state,
        }
    }

    fn bpm(&self) -> Option<f32> {
        if self.onset_times_ms.len() < 3 {
            return None;
        }
        let mut deltas: Vec<u64> = self
            .onset_times_ms
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|d| (200..2000).contains(d))
            .collect();
        if deltas.is_empty() {
            return None;
        }
        deltas.sort_unstable();
        let median = deltas[deltas.len() / 2] as f32;
        Some(60_000.0 / median)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_clock_preserves_fractional_milliseconds() {
        let mut d = BeatDetector::new(44_100);
        for _ in 0..441 {
            d.buf = vec![0.0; WINDOW];
            d.process_window_with_spectrum(true);
        }
        // 441 * 1024 frames at 44.1 kHz is exactly 10.24 s. Per-window
        // integer division would instead lose 97 ms over the same span.
        assert_eq!(d.cursor_ms, 10_240);
    }

    fn sine(freq: f32, sr: u32, secs: f32) -> Vec<f32> {
        (0..(sr as f32 * secs) as usize)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / sr as f32).sin() * 0.5)
            .collect()
    }

    fn kick_train(sr: u32, bpm: f32, secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        let period = sr as f32 * 60.0 / bpm;
        (0..n)
            .map(|i| {
                let phase = i as f32 % period;
                if phase < 0.02 * sr as f32 {
                    (-phase / (0.004 * sr as f32)).exp() * 0.9
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn silence_rests() {
        let mut d = BeatDetector::new(48_000);
        let u = d.push(&vec![0.0f32; 48_000]);
        assert!(u.level < 0.01);
        assert!(!u.beat);
    }

    #[test]
    fn first_onset_is_not_blocked_by_a_phantom_startup_beat() {
        let mut d = BeatDetector::new(48_000);
        d.push(&[0.0f32; 1024]);
        let mut onset = [0.0f32; 1024];
        onset[0] = 1.0;
        assert!(d.push(&onset).beat);
    }

    #[test]
    fn steady_sine_no_beats() {
        let mut d = BeatDetector::new(48_000);
        let sig = sine(440.0, 48_000, 2.0);
        let mut beats = 0;
        for chunk in sig.chunks(4096) {
            if d.push(chunk).beat {
                beats += 1;
            }
        }
        assert!(beats <= 1, "steady sine must not beat (got {beats})");
    }

    #[test]
    fn pulse_train_beats_and_bpm() {
        let sr = 48_000;
        let mut d = BeatDetector::new(sr);
        let sig = kick_train(sr, 120.0, 6.0);
        let mut beats = 0;
        let mut last_bpm = None;
        for chunk in sig.chunks(2048) {
            let u = d.push(chunk);
            if u.beat {
                beats += 1;
            }
            if u.bpm.is_some() {
                last_bpm = u.bpm;
            }
        }
        // 120bpm over 6s -> ~11-12 kicks; detection should see most.
        assert!((6..=14).contains(&beats), "beats={beats}");
        let bpm = last_bpm.expect("bpm estimate");
        assert!((100.0..=140.0).contains(&bpm), "bpm={bpm}");
    }

    #[test]
    fn sine_lights_its_band() {
        // 440 Hz sits in the ~3rd log-spaced bin (40..16k, 16 bands).
        let mut d = BeatDetector::new(48_000);
        d.push(&sine(440.0, 48_000, 1.0));
        let u = d.push(&sine(440.0, 48_000, 1.0));
        let max_i = u
            .bands
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(i, _)| i)
            .unwrap();
        // Bin freqs: 40*exp(ln(400)*i/15) → 440 lands on bin 6 (~444 Hz).
        assert_eq!(max_i, 6, "bands={:?}", u.bands);
        assert!(u.bands[max_i] > 0.3);
        // The far top band stays low.
        assert!(u.bands[15] < 0.15);
    }

    #[test]
    fn inactive_spectrum_decays_without_losing_loudness_analysis() {
        let mut d = BeatDetector::new(48_000);
        let sig = sine(440.0, 48_000, 1.0);
        let active = d.push(&sig);
        let active_band = active.bands[6];
        assert!(active_band > 0.3);
        assert!(active.level > 0.2);

        let mut inactive = active;
        for _ in 0..30 {
            inactive = d.push_with_spectrum(&sig[..4096], false);
        }
        assert!(inactive.level > 0.2, "level={}", inactive.level);
        assert!(
            inactive.bands[6] < active_band * 0.2,
            "active={active_band} inactive={}",
            inactive.bands[6]
        );
    }

    #[test]
    fn silence_has_flat_spectrum() {
        let mut d = BeatDetector::new(48_000);
        let u = d.push(&vec![0.0f32; 48_000]);
        assert!(u.bands.iter().all(|&b| b < 0.01));
    }

    #[test]
    fn level_eases_down() {
        let mut d = BeatDetector::new(48_000);
        d.push(&sine(200.0, 48_000, 0.5));
        let loud = d.push(&[0.0f32; 1024]).level;
        assert!(loud > 0.1);
        for _ in 0..100 {
            d.push(&[0.0f32; 1024]);
        }
        let quiet = d.push(&[0.0f32; 1024]).level;
        assert!(quiet < loud * 0.3, "level={quiet} after silence");
    }
}
