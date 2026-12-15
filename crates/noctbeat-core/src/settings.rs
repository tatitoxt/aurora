//! Persisted user settings: JSON file, versioned, corrupt-proof.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

pub const CURRENT_VERSION: u32 = 1;

fn default_dynamic() -> bool {
    true
}

/// User theme: a preset name plus optional accent overrides applied on top.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    pub name: String,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub accent2: Option<String>,
    /// Accent colors follow the playing track's artwork palette. Manual
    /// accent/accent2 picks always win over the artwork colors.
    #[serde(default = "default_dynamic")]
    pub dynamic: bool,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            name: "noct".into(),
            accent: None,
            accent2: None,
            dynamic: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub version: u32,
    /// Show the track artwork with a beat/progress ring in the tray icon.
    #[serde(default = "default_true")]
    pub tray_live_icon: bool,
    #[serde(default)]
    pub license_key: Option<String>,
    /// Floating HUD mini-player window.
    #[serde(default = "default_true")]
    pub hud_enabled: bool,
    /// Pin the HUD above other windows; false lets it sink behind them.
    #[serde(default = "default_true")]
    pub hud_always_on_top: bool,
    /// Last on-screen position, restored on launch.
    #[serde(default)]
    pub hud_position: Option<(i32, i32)>,
    /// Folder the local library scans on demand.
    #[serde(default)]
    pub music_dir: Option<String>,
    /// Visual theme preset + accent overrides.
    #[serde(default)]
    pub theme: ThemeSettings,
    /// Lyrics presentation: "lines" (scrolling list) or "karaoke" (word fill).
    #[serde(default = "default_lyrics_mode")]
    pub lyrics_mode: String,
    /// Stage backdrop plays the track's official music video when one is
    /// known (YouTube tab via the Bridge); false keeps the artwork backdrop.
    #[serde(default = "default_true")]
    pub video_backdrop: bool,
    /// Animated "liquid" gradient blobs behind player surfaces, tinted by
    /// the artwork palette; false keeps the static backdrop.
    #[serde(default = "default_true")]
    pub ambient_bg: bool,
    /// Stage draws no backdrop of its own, so the desktop wallpaper shows
    /// through the transparent window (macOS/Windows; Linux stays opaque).
    #[serde(default)]
    pub transparent_bg: bool,
    /// Glass panel opacity 0-100; lower lets more of the desktop show through.
    #[serde(default = "default_glass_opacity")]
    pub glass_opacity: u32,
    /// Audio output device name (e.g. a Bluetooth speaker); None = OS default.
    #[serde(default)]
    pub audio_output: Option<String>,
    /// Crossfade length in ms applied to the natural track advance;
    /// 0 keeps the hard cut between tracks.
    #[serde(default = "default_crossfade")]
    pub crossfade_ms: u64,
    /// Name of the active EQ preset ("flat", "bass", "vocal", "treble",
    /// "custom" when the user moved a slider).
    #[serde(default = "default_eq_preset")]
    pub eq_preset: String,
    /// Per-band gain in dB (5 bands: 60/250/1k/4k/12k Hz). Empty = flat.
    #[serde(default)]
    pub eq_bands: Vec<f32>,
    /// Master sound effect: "off" (default), "reverb", "8d", "echo" —
    /// applied live in the decode chain.
    #[serde(default = "default_sound_fx")]
    pub sound_fx: String,
    /// UI language: "en" | "es" | "pt" | "fr" | "de" | "it" | "ja" | "zh" | "ko".
    #[serde(default = "default_language")]
    pub language: String,
    /// Karaoke lyric animation: "fade" (default), "slide", "pop",
    /// "typewriter", "pulse", "none".
    #[serde(default = "default_lyric_anim")]
    pub lyric_anim: String,
    /// Floating always-on-top desktop lyrics overlay.
    #[serde(default)]
    pub desk_lyrics_enabled: bool,
    /// Last on-screen position of the lyrics overlay, restored on launch.
    #[serde(default)]
    pub desk_lyrics_position: Option<(i32, i32)>,
    /// End-of-track sleep timer: pause instead of advancing when the
    /// current track finishes naturally (local playback).
    #[serde(default)]
    pub sleep_end_of_track: bool,
    /// Absolute epoch ms when the sleep timer fires and playback pauses.
    /// Persisted so a relaunched app still honors a running timer.
    #[serde(default)]
    pub sleep_timer_ends_ms: Option<u64>,
    /// Restore the last queue paused at the saved position on launch
    /// (the "Continue Playing" state).
    #[serde(default = "default_true")]
    pub resume_on_launch: bool,
    /// Desktop notification when the track changes.
    #[serde(default = "default_true")]
    pub notify_track_change: bool,
    /// Spotify-style private session: playback is not written to listening
    /// history, Stats or Wrapped, nor passively shared through Discord RPC.
    #[serde(default)]
    pub private_session: bool,
    /// Publish now-playing to Discord Rich Presence. Only takes effect
    /// when branding.json carries a real `discordClientId`.
    #[serde(default = "default_true")]
    pub discord_rpc: bool,
    /// Display name shared with friends when hosting a Listen session.
    /// None uses a neutral product default rather than leaking the OS user.
    #[serde(default)]
    pub listen_name: Option<String>,
}

fn default_sound_fx() -> String {
    "off".into()
}

fn default_language() -> String {
    "en".into()
}

fn default_lyric_anim() -> String {
    "fade".into()
}
fn default_eq_preset() -> String {
    "flat".into()
}

fn default_crossfade() -> u64 {
    3_000
}

fn default_true() -> bool {
    true
}

fn default_glass_opacity() -> u32 {
    68
}

fn default_lyrics_mode() -> String {
    "lines".into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            tray_live_icon: true,
            license_key: None,
            hud_enabled: true,
            hud_always_on_top: true,
            hud_position: None,
            music_dir: None,
            theme: ThemeSettings::default(),
            lyrics_mode: default_lyrics_mode(),
            video_backdrop: true,
            ambient_bg: true,
            transparent_bg: false,
            glass_opacity: default_glass_opacity(),
            audio_output: None,
            crossfade_ms: default_crossfade(),
            eq_preset: default_eq_preset(),
            eq_bands: Vec::new(),
            sound_fx: default_sound_fx(),
            language: default_language(),
            lyric_anim: default_lyric_anim(),
            desk_lyrics_enabled: false,
            desk_lyrics_position: None,
            sleep_end_of_track: false,
            sleep_timer_ends_ms: None,
            resume_on_launch: true,
            notify_track_change: true,
            private_session: false,
            discord_rpc: true,
            listen_name: None,
        }
    }
}

impl Settings {
    /// Load from `path`. Missing file, unreadable or corrupt JSON all yield
    /// defaults — settings must never crash the app.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut s) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::default();
        };
        if !s.is_object() {
            return Self::default();
        }
        let version = s.get("version").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if version < CURRENT_VERSION {
            // Migration path: fill anything missing with defaults.
            let defaults = serde_json::to_value(Self::default()).unwrap();
            merge_missing(&mut s, &defaults);
            s["version"] = serde_json::json!(CURRENT_VERSION);
        }
        serde_json::from_value(s).unwrap_or_default()
    }

    /// Atomic-ish write: tmp file then rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

fn merge_missing(target: &mut serde_json::Value, defaults: &serde_json::Value) {
    if let (Some(t), Some(d)) = (target.as_object_mut(), defaults.as_object()) {
        for (k, v) in d {
            t.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("noctbeat-settings-{}-{}", std::process::id(), name))
    }

    #[test]
    fn missing_file_is_defaults() {
        let s = Settings::load(&tmp("nope.json"));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn corrupt_file_is_defaults() {
        let p = tmp("corrupt.json");
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn roundtrip() {
        let p = tmp("round.json");
        let s = Settings {
            crossfade_ms: 4000,
            license_key: Some("K".into()),
            ..Default::default()
        };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn old_version_migrates() {
        let p = tmp("old.json");
        // v0 file without version/license; removed edge-glow keys are ignored.
        std::fs::write(
            &p,
            r##"{"edgeThicknessPx":12,"glowStrength":0.5,"brightness":0.9,
               "colorMode":{"mode":"artwork"},"customColor":"#111111",
               "batterySaver":true,"hideInFullscreen":false}"##,
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.version, CURRENT_VERSION);
        assert!(s.license_key.is_none());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn v1_file_without_hud_fields_gets_hud_defaults() {
        let p = tmp("v1nohud.json");
        std::fs::write(&p, r##"{"version":1,"licenseKey":null}"##).unwrap();
        let s = Settings::load(&p);
        assert!(s.hud_enabled);
        assert!(s.hud_always_on_top);
        assert_eq!(s.hud_position, None);
        let _ = std::fs::remove_file(&p);
    }
}
