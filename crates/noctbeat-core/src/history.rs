//! Listening history: persisted play records and aggregate stats.
//!
//! The shell feeds one `PlayRecord` per track once it counts as a play
//! (30 s heard, or the whole track when it is shorter). Records live in a
//! JSON file beside settings.json — corrupt-proof, capped, atomic writes.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Oldest records are dropped past this cap — a lifetime of plays never
/// grows the file unboundedly.
const MAX_RECORDS: usize = 5_000;
/// Wall-clock ms that counts a listen as a play (Spotify uses the same
/// threshold). Tracks shorter than this count in full.
pub const MIN_PLAY_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayRecord {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    /// "local", "mpris", "demo", ... — where playback came from.
    pub source: String,
    pub duration_ms: u64,
    pub ms_listened: u64,
    /// Unix ms when the track started playing.
    pub played_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub records: Vec<PlayRecord>,
}

/// UTC instant where a local-timezone offset becomes effective. The first
/// entry is also the baseline for older timestamps in a bounded table.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TzOffsetChange {
    pub at_ms: u64,
    /// Minutes to add to UTC (negative west of UTC).
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopEntry {
    pub name: String,
    /// Track artist; empty for artist entries.
    pub sub: String,
    pub plays: u64,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayStat {
    /// "YYYY-MM-DD" in the aggregation timezone.
    pub date: String,
    pub plays: u64,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wrapped {
    /// Calendar month the recap covers, "YYYY-MM".
    pub month: String,
    pub total_ms: u64,
    pub plays: u64,
    pub unique_tracks: u64,
    pub unique_artists: u64,
    /// Consecutive days with at least one play ending at the month's last
    /// listened day (or its last day).
    pub streak_days: u64,
    /// Most listened calendar day in the month.
    pub best_day: Option<DayStat>,
    pub top_tracks: Vec<TopEntry>,
    pub top_artists: Vec<TopEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistStats {
    pub artist: String,
    pub plays: u64,
    pub total_ms: u64,
    /// The artist's tracks ranked by plays (untruncated).
    pub tracks: Vec<TopEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub total_ms: u64,
    pub plays: u64,
    pub top_tracks: Vec<TopEntry>,
    pub top_artists: Vec<TopEntry>,
    /// One row per day ending today, oldest first.
    pub days: Vec<DayStat>,
}

/// `ms_listened` needed for a play to count.
pub fn play_threshold_ms(duration_ms: u64) -> u64 {
    if duration_ms == 0 {
        MIN_PLAY_MS
    } else {
        duration_ms.min(MIN_PLAY_MS)
    }
}

/// Trimmed spelling -> (plays, ms), so aggregated names keep the most
/// listened human-readable tag rather than whichever variant came first.
#[derive(Default)]
struct DisplaySpellings(BTreeMap<String, (u64, u64)>);

impl DisplaySpellings {
    fn add(&mut self, spelling: &str, ms: u64) {
        let entry = self.0.entry(spelling.trim().to_string()).or_default();
        entry.0 += 1;
        entry.1 += ms;
    }

    fn display(&self) -> String {
        self.0
            .iter()
            .max_by(|(_, a), (_, b)| a.0.cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(name, _)| name.clone())
            .unwrap_or_default()
    }
}

#[derive(Default)]
struct ArtistAggregate {
    plays: u64,
    ms: u64,
    spellings: DisplaySpellings,
}

impl ArtistAggregate {
    fn add(&mut self, artist: &str, ms: u64) {
        self.plays += 1;
        self.ms += ms;
        self.spellings.add(artist, ms);
    }

    fn display_name(&self) -> String {
        self.spellings.display()
    }
}

#[derive(Default)]
struct TrackAggregate {
    plays: u64,
    ms: u64,
    titles: DisplaySpellings,
    artists: DisplaySpellings,
}

impl TrackAggregate {
    fn add(&mut self, title: &str, artist: &str, ms: u64) {
        self.plays += 1;
        self.ms += ms;
        self.titles.add(title, ms);
        self.artists.add(artist, ms);
    }

    fn entry(&self) -> TopEntry {
        TopEntry {
            name: self.titles.display(),
            sub: self.artists.display(),
            plays: self.plays,
            ms: self.ms,
        }
    }
}

fn artist_key(artist: &str) -> String {
    artist.trim().to_lowercase()
}

fn track_key(title: &str, artist: &str) -> (String, String) {
    (title.trim().to_lowercase(), artist_key(artist))
}

impl History {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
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

    pub fn record(&mut self, r: PlayRecord) {
        self.records.push(r);
        if self.records.len() > MAX_RECORDS {
            let drop = self.records.len() - MAX_RECORDS;
            self.records.drain(..drop);
        }
    }

    /// Aggregate in UTC. Prefer `stats_with_timezone` for user-facing stats.
    pub fn stats(&self, days: usize, now_ms: u64) -> Stats {
        self.stats_with_offset(days, now_ms, 0)
    }

    /// Aggregate with one fixed offset. Useful for tests and fixed-offset zones.
    pub fn stats_with_offset(&self, days: usize, now_ms: u64, tz_offset_ms: i64) -> Stats {
        self.stats_inner(days, now_ms, |ms| local_day(ms, tz_offset_ms))
    }

    /// Aggregate with exact timezone offset transitions supplied by the
    /// client's clock. `tz_offsets` must be sorted by `at_ms`; its first entry
    /// is the baseline for timestamps before the table.
    pub fn stats_with_timezone(
        &self,
        days: usize,
        now_ms: u64,
        tz_offsets: &[TzOffsetChange],
    ) -> Stats {
        self.stats_inner(days, now_ms, |ms| {
            local_day(ms, tz_offset_ms_at(ms, tz_offsets))
        })
    }

    /// Aggregate: totals, top tracks/artists, and a `days`-long daily
    /// activity strip ending today.
    fn stats_inner(&self, days: usize, now_ms: u64, day_for: impl Fn(u64) -> i64) -> Stats {
        let mut plays = 0u64;
        let mut total_ms = 0u64;
        let mut tracks: BTreeMap<(String, String), TrackAggregate> = BTreeMap::new();
        let mut artists: BTreeMap<String, ArtistAggregate> = BTreeMap::new();
        let today = day_for(now_ms);
        let mut by_day: BTreeMap<i64, (u64, u64)> = BTreeMap::new();
        for r in &self.records {
            plays += 1;
            total_ms += r.ms_listened;
            tracks
                .entry(track_key(&r.title, &r.artist))
                .or_default()
                .add(&r.title, &r.artist, r.ms_listened);
            if !r.artist.trim().is_empty() {
                artists
                    .entry(artist_key(&r.artist))
                    .or_default()
                    .add(&r.artist, r.ms_listened);
            }
            let d = day_for(r.played_at_ms);
            if d + days as i64 > today {
                let e = by_day.entry(d).or_default();
                e.0 += 1;
                e.1 += r.ms_listened;
            }
        }
        let mut top_tracks: Vec<TopEntry> = tracks
            .into_values()
            .map(|aggregate| aggregate.entry())
            .collect();
        top_tracks.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.ms.cmp(&a.ms)));
        top_tracks.truncate(10);
        let mut top_artists: Vec<TopEntry> = artists
            .into_values()
            .map(|aggregate| TopEntry {
                name: aggregate.display_name(),
                sub: String::new(),
                plays: aggregate.plays,
                ms: aggregate.ms,
            })
            .collect();
        top_artists.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.ms.cmp(&a.ms)));
        top_artists.truncate(10);
        let first = today + 1 - days as i64;
        let days: Vec<DayStat> = (first..=today)
            .map(|d| {
                let (plays, ms) = by_day.get(&d).copied().unwrap_or((0, 0));
                DayStat {
                    date: civil_date(d),
                    plays,
                    ms,
                }
            })
            .collect();
        Stats {
            total_ms,
            plays,
            top_tracks,
            top_artists,
            days,
        }
    }

    /// Per-artist totals plus that artist's tracks ranked by plays —
    /// untruncated, unlike `stats`' global top-10 lists.
    pub fn artist_stats(&self, artist: &str) -> ArtistStats {
        // Same normalization the artist page applies to library tracks:
        // trimmed, Unicode-aware lowercase (eq_ignore_ascii_case would miss
        // whitespace-padded or non-ASCII tags the page groups together).
        let key = artist_key(artist);
        let mut plays = 0u64;
        let mut total_ms = 0u64;
        let mut tracks: BTreeMap<(String, String), TrackAggregate> = BTreeMap::new();
        for r in &self.records {
            if artist_key(&r.artist) != key {
                continue;
            }
            plays += 1;
            total_ms += r.ms_listened;
            tracks
                .entry(track_key(&r.title, &r.artist))
                .or_default()
                .add(&r.title, &r.artist, r.ms_listened);
        }
        let mut top: Vec<TopEntry> = tracks
            .into_values()
            .map(|aggregate| TopEntry {
                sub: artist.to_string(),
                ..aggregate.entry()
            })
            .collect();
        top.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.ms.cmp(&a.ms)));
        ArtistStats {
            artist: artist.to_string(),
            plays,
            total_ms,
            tracks: top,
        }
    }

    /// Monthly recap in UTC. Prefer `wrapped_with_timezone` for user-facing recaps.
    pub fn wrapped(&self, now_ms: u64) -> Wrapped {
        self.wrapped_with_offset(now_ms, 0)
    }

    /// Monthly recap with one fixed offset. Useful for tests and fixed-offset zones.
    pub fn wrapped_with_offset(&self, now_ms: u64, tz_offset_ms: i64) -> Wrapped {
        self.wrapped_inner(now_ms, |ms| local_day(ms, tz_offset_ms))
    }

    /// Monthly recap with exact timezone offset transitions supplied by the
    /// client's clock. `tz_offsets` must be sorted by `at_ms`; its first entry
    /// is the baseline for timestamps before the table.
    pub fn wrapped_with_timezone(&self, now_ms: u64, tz_offsets: &[TzOffsetChange]) -> Wrapped {
        self.wrapped_inner(now_ms, |ms| local_day(ms, tz_offset_ms_at(ms, tz_offsets)))
    }

    /// Monthly recap for the calendar month containing `now_ms`: totals,
    /// uniques, listening streak, best day and top-5 lists.
    fn wrapped_inner(&self, now_ms: u64, day_for: impl Fn(u64) -> i64) -> Wrapped {
        let month = civil_date(day_for(now_ms))[..7].to_string();
        let mut plays = 0u64;
        let mut total_ms = 0u64;
        let mut track_keys = std::collections::HashSet::new();
        // One physical/library playback identity can appear under different
        // metadata spellings (notably playlist EXTINF overrides). Canonicalize
        // aliases by track id before counting logical normalized songs.
        let mut canonical_track_keys = std::collections::HashMap::new();
        let mut artist_names = std::collections::HashSet::new();
        let mut tracks: BTreeMap<(String, String), TrackAggregate> = BTreeMap::new();
        let mut artists: BTreeMap<String, ArtistAggregate> = BTreeMap::new();
        let mut by_day: BTreeMap<i64, (u64, u64)> = BTreeMap::new();
        for r in &self.records {
            let d = day_for(r.played_at_ms);
            if !civil_date(d).starts_with(&month) {
                continue;
            }
            plays += 1;
            total_ms += r.ms_listened;
            let key = track_key(&r.title, &r.artist);
            let canonical = canonical_track_keys
                .entry(r.track_id.clone())
                .or_insert_with(|| key.clone());
            track_keys.insert(canonical.clone());
            if !r.artist.trim().is_empty() {
                artist_names.insert(artist_key(&r.artist));
            }
            tracks
                .entry(track_key(&r.title, &r.artist))
                .or_default()
                .add(&r.title, &r.artist, r.ms_listened);
            if !r.artist.trim().is_empty() {
                artists
                    .entry(artist_key(&r.artist))
                    .or_default()
                    .add(&r.artist, r.ms_listened);
            }
            let e = by_day.entry(d).or_default();
            e.0 += 1;
            e.1 += r.ms_listened;
        }
        let mut streak_days = 0u64;
        if let Some(&last) = by_day.keys().next_back() {
            let mut d = last;
            while by_day.contains_key(&d) {
                streak_days += 1;
                d -= 1;
            }
        }
        let best_day = by_day
            .iter()
            .max_by_key(|(_, (plays, ms))| (*plays, *ms))
            .map(|(d, (plays, ms))| DayStat {
                date: civil_date(*d),
                plays: *plays,
                ms: *ms,
            });
        let mut top_tracks: Vec<TopEntry> = tracks
            .into_values()
            .map(|aggregate| aggregate.entry())
            .collect();
        top_tracks.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.ms.cmp(&a.ms)));
        top_tracks.truncate(5);
        let mut top_artists: Vec<TopEntry> = artists
            .into_values()
            .map(|aggregate| TopEntry {
                name: aggregate.display_name(),
                sub: String::new(),
                plays: aggregate.plays,
                ms: aggregate.ms,
            })
            .collect();
        top_artists.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.ms.cmp(&a.ms)));
        top_artists.truncate(5);
        Wrapped {
            month,
            total_ms,
            plays,
            unique_tracks: track_keys.len() as u64,
            unique_artists: artist_names.len() as u64,
            streak_days,
            best_day,
            top_tracks,
            top_artists,
        }
    }
}

const DAY_MS: i128 = 86_400_000;

fn clamp_offset_minutes(offset_minutes: i32) -> i32 {
    offset_minutes.clamp(-14 * 60, 14 * 60)
}

/// Offset in milliseconds for `ms` from a sorted transition table. The first
/// row is a baseline, not a hard start date, so older records still use the
/// oldest known offset instead of silently falling back to UTC.
fn tz_offset_ms_at(ms: u64, tz_offsets: &[TzOffsetChange]) -> i64 {
    let Some(first) = tz_offsets.first() else {
        return 0;
    };
    let mut offset = clamp_offset_minutes(first.offset_minutes);
    for change in tz_offsets {
        if change.at_ms > ms {
            break;
        }
        offset = clamp_offset_minutes(change.offset_minutes);
    }
    offset as i64 * 60_000
}

/// Unix-ms timestamp → local day number after applying `tz_offset_ms`.
/// Euclidean division keeps the half hour before epoch zero on the correct
/// local day too.
fn local_day(ms: u64, tz_offset_ms: i64) -> i64 {
    ((ms as i128 + tz_offset_ms as i128).div_euclid(DAY_MS)) as i64
}

/// Days since the Unix epoch → "YYYY-MM-DD" (Hinnant's civil algorithm).
fn civil_date(z: i64) -> String {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, title: &str, artist: &str, ms: u64, at_ms: u64) -> PlayRecord {
        PlayRecord {
            track_id: id.into(),
            title: title.into(),
            artist: artist.into(),
            source: "local".into(),
            duration_ms: 200_000,
            ms_listened: ms,
            played_at_ms: at_ms,
        }
    }

    #[test]
    fn threshold_full_track_when_short() {
        assert_eq!(play_threshold_ms(0), 30_000);
        assert_eq!(play_threshold_ms(20_000), 20_000);
        assert_eq!(play_threshold_ms(240_000), 30_000);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_439), "2025-12-17");
        assert_eq!(civil_date(20_454), "2026-01-01");
        assert_eq!(civil_date(20_470), "2026-01-17");
    }

    #[test]
    fn aggregates_top_entries_and_days() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        for _ in 0..3 {
            h.record(rec("a", "Song A", "Artist X", 150_000, day));
        }
        h.record(rec("b", "Song B", "Artist Y", 90_000, day + 1000));
        h.record(rec("a", "Song A", "Artist X", 200_000, day - 86_400_000));
        // Far outside the 2-day window: excluded from `days` but still in totals.
        h.record(rec(
            "c",
            "Song C",
            "Artist Z",
            50_000,
            day - 20 * 86_400_000,
        ));
        let s = h.stats(2, day);
        assert_eq!(s.plays, 6);
        assert_eq!(s.top_tracks[0].name, "Song A");
        assert_eq!(s.top_tracks[0].plays, 4);
        assert_eq!(s.top_tracks[0].ms, 650_000);
        assert_eq!(s.top_artists[0].name, "Artist X");
        assert_eq!(s.days.len(), 2);
        assert_eq!(s.days[1].plays, 4);
        assert_eq!(s.days[0].plays, 1);
    }

    #[test]
    fn wrapped_counts_month_uniques_and_streak() {
        let day = |d: i64| (20_470 + d) as u64 * 86_400_000; // 2026-01-17 +d
        let mut h = History::default();
        // 3-day streak: Jan 15, 16, 17; a play on Jan 10 breaks it.
        h.record(rec("a", "Song A", "Artist X", 100_000, day(-2)));
        h.record(rec("b", "Song B", "Artist Y", 200_000, day(-1)));
        h.record(rec("a", "Song A", "Artist X", 150_000, day(0)));
        h.record(rec("a", "Song A", "Artist X", 150_000, day(0) + 500));
        h.record(rec("c", "Song C", "Artist Z", 50_000, day(-7)));
        // December: excluded.
        h.record(rec("d", "Song D", "Artist W", 999_000, day(-20)));
        let w = h.wrapped(day(0));
        assert_eq!(w.month, "2026-01");
        assert_eq!(w.plays, 5);
        assert_eq!(w.total_ms, 650_000);
        assert_eq!(w.unique_tracks, 3);
        assert_eq!(w.unique_artists, 3);
        assert_eq!(w.streak_days, 3);
        assert_eq!(w.best_day.as_ref().unwrap().date, "2026-01-17");
        assert_eq!(w.top_tracks[0].name, "Song A");
        assert_eq!(w.top_tracks[0].plays, 3);
        assert_eq!(w.top_artists[0].name, "Artist X");
        assert!(w.top_tracks.iter().all(|t| t.name != "Song D"));
    }

    #[test]
    fn artist_spelling_variants_are_combined_before_top_artist_cutoff() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        for i in 0..10 {
            for j in 0..10 {
                h.record(rec(
                    &format!("o{i}-{j}"),
                    "Other song",
                    &format!("Other artist {i}"),
                    100_000,
                    day,
                ));
            }
        }
        for i in 0..7 {
            h.record(rec(&format!("x{i}"), "Song X", "Artist X", 100_000, day));
        }
        for i in 0..6 {
            h.record(rec(
                &format!("xs{i}"),
                "Song X",
                "  artist x ",
                100_000,
                day,
            ));
        }

        let s = h.stats(2, day);
        assert_eq!(s.top_artists[0].name, "Artist X");
        assert_eq!(s.top_artists[0].plays, 13);
        assert_eq!(
            s.top_artists
                .iter()
                .filter(|artist| artist.name.trim().eq_ignore_ascii_case("artist x"))
                .count(),
            1
        );
    }

    #[test]
    fn wrapped_counts_artist_spelling_variants_as_one_unique_artist() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        h.record(rec("a", "Song A", "Artist X", 100_000, day));
        h.record(rec("b", "Song B", " artist x ", 100_000, day));

        let w = h.wrapped(day);
        assert_eq!(w.unique_artists, 1);
        assert_eq!(w.top_artists.len(), 1);
        assert_eq!(w.top_artists[0].plays, 2);
    }

    #[test]
    fn track_spelling_variants_are_combined_in_stats_and_wrapped() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        for i in 0..3 {
            h.record(rec(&format!("a{i}"), "Song", "Artist X", 100_000, day));
        }
        for i in 0..2 {
            h.record(rec(&format!("b{i}"), " song ", " artist x ", 100_000, day));
        }

        let s = h.stats(2, day);
        assert_eq!(s.top_tracks.len(), 1);
        assert_eq!(s.top_tracks[0].name, "Song");
        assert_eq!(s.top_tracks[0].sub, "Artist X");
        assert_eq!(s.top_tracks[0].plays, 5);

        let w = h.wrapped(day);
        assert_eq!(w.top_tracks.len(), 1);
        assert_eq!(w.top_tracks[0].plays, 5);
    }

    #[test]
    fn wrapped_counts_track_spelling_variants_as_one_unique_track() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        h.record(rec("id-a", "Song", "Artist X", 100_000, day));
        h.record(rec("id-b", " song ", " artist x ", 100_000, day));

        let w = h.wrapped(day);
        assert_eq!(w.unique_tracks, 1);
        assert_eq!(w.top_tracks.len(), 1);
    }

    #[test]
    fn wrapped_counts_one_playback_identity_once_across_metadata_aliases() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        h.record(rec(
            "same-file",
            "Tagged title",
            "Tagged artist",
            100_000,
            day,
        ));
        h.record(rec(
            "same-file",
            "Playlist title",
            "Playlist artist",
            100_000,
            day,
        ));

        let w = h.wrapped(day);
        assert_eq!(w.unique_tracks, 1);
    }

    #[test]
    fn artist_stats_combines_track_title_spelling_variants() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        h.record(rec("a", "Song", "Artist X", 100_000, day));
        h.record(rec("a2", "Song", "Artist X", 100_000, day));
        h.record(rec("b", " song ", " artist x ", 100_000, day));

        let stats = h.artist_stats("Artist X");
        assert_eq!(stats.tracks.len(), 1);
        assert_eq!(stats.tracks[0].name, "Song");
        assert_eq!(stats.tracks[0].plays, 3);
    }

    #[test]
    fn stats_can_group_days_in_a_local_timezone() {
        let utc_midnight = 20_470 * 86_400_000; // 2026-01-17T00:00Z
        let mut h = History::default();
        // 01:30 UTC is still the previous local day at UTC-3.
        h.record(rec(
            "a",
            "Song A",
            "Artist X",
            100_000,
            utc_midnight + 5_400_000,
        ));
        let s = h.stats_with_offset(2, utc_midnight + 7_200_000, -3 * 3_600_000);
        assert_eq!(s.days[1].date, "2026-01-16");
        assert_eq!(s.days[1].plays, 1);
        assert_eq!(
            h.stats(2, utc_midnight + 7_200_000).days[1].date,
            "2026-01-17"
        );
    }

    #[test]
    fn wrapped_month_boundary_follows_the_local_timezone() {
        // 2026-02-01T01:00Z is 2026-01-31T22:00 at UTC-3.
        let feb_utc = 20_485 * 86_400_000;
        let mut h = History::default();
        h.record(rec("a", "Song A", "Artist X", 100_000, feb_utc + 3_600_000));
        assert_eq!(h.wrapped(feb_utc + 3_600_000).month, "2026-02");
        let w = h.wrapped_with_offset(feb_utc + 3_600_000, -3 * 3_600_000);
        assert_eq!(w.month, "2026-01");
        assert_eq!(w.plays, 1);
        assert_eq!(w.best_day.as_ref().unwrap().date, "2026-01-31");
    }

    #[test]
    fn timezone_transitions_apply_the_offset_valid_at_each_play() {
        let utc_midnight = 20_470 * 86_400_000; // 2026-01-17T00:00Z
        let transition = utc_midnight + 3_600_000;
        let offsets = [
            TzOffsetChange {
                at_ms: utc_midnight - 86_400_000,
                offset_minutes: -180,
            },
            TzOffsetChange {
                at_ms: transition,
                offset_minutes: -120,
            },
        ];
        let mut h = History::default();
        // 00:30 UTC before the transition is 21:30 previous day at UTC-3.
        h.record(rec(
            "a",
            "Before",
            "Artist X",
            100_000,
            utc_midnight + 1_800_000,
        ));
        // 02:30 UTC after the transition is 00:30 the same day at UTC-2.
        h.record(rec(
            "b",
            "After",
            "Artist X",
            100_000,
            transition + 5_400_000,
        ));
        let s = h.stats_with_timezone(2, transition + 7_200_000, &offsets);
        assert_eq!(s.days[0].date, "2026-01-16");
        assert_eq!(s.days[0].plays, 1);
        assert_eq!(s.days[1].date, "2026-01-17");
        assert_eq!(s.days[1].plays, 1);
    }

    #[test]
    fn artist_stats_is_per_artist_and_untruncated() {
        let day = 20_470 * 86_400_000;
        let mut h = History::default();
        // 15 tracks by Artist X — past stats()' top-10 truncation.
        for i in 0..15 {
            h.record(rec(
                &format!("x{i}"),
                &format!("Song {i:02}"),
                "Artist X",
                100_000 + i as u64,
                day,
            ));
        }
        h.record(rec("y", "Other", "Artist Y", 500_000, day));
        // Case-insensitive match.
        h.record(rec("z", "Case", "artist x", 60_000, day));
        // Whitespace-padded and non-ASCII tags match too.
        h.record(rec("w", "Spaced", "  Artist X ", 40_000, day));
        h.record(rec(
            "v",
            "Accented",
            "Artist X".to_uppercase().as_str(),
            30_000,
            day,
        ));
        let s = h.artist_stats("Artist X");
        assert_eq!(s.plays, 18);
        assert_eq!(s.tracks.len(), 18);
        assert_eq!(s.tracks[0].plays, 1);
        assert!(s.tracks.iter().all(|t| t.sub == "Artist X"));
        assert!(h.artist_stats("Nobody").tracks.is_empty());
    }

    #[test]
    fn wrapped_empty_month_is_zero() {
        let h = History::default();
        let w = h.wrapped(20_470 * 86_400_000);
        assert_eq!(w.plays, 0);
        assert_eq!(w.streak_days, 0);
        assert!(w.best_day.is_none());
        assert!(w.top_tracks.is_empty());
    }

    #[test]
    fn record_cap_drops_oldest() {
        let mut h = History::default();
        for i in 0..MAX_RECORDS + 5 {
            h.record(rec(&format!("{i}"), "T", "A", 1, i as u64));
        }
        assert_eq!(h.records.len(), MAX_RECORDS);
        assert_eq!(h.records[0].track_id, "5");
    }

    #[test]
    fn corrupt_file_is_empty_history() {
        let p = std::env::temp_dir().join(format!("noctbeat-hist-{}", std::process::id()));
        std::fs::write(&p, "{nope").unwrap();
        assert_eq!(History::load(&p), History::default());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn roundtrip() {
        let p = std::env::temp_dir().join(format!("noctbeat-hist2-{}", std::process::id()));
        let mut h = History::default();
        h.record(rec("a", "Song A", "Artist X", 100, 42));
        h.save(&p).unwrap();
        assert_eq!(History::load(&p), h);
        let _ = std::fs::remove_file(&p);
    }
}
