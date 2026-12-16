//! Local library scan: walk a folder, read tags, produce queue items.

use crate::media::Track;
use crate::player::QueueItem;
use std::path::{Path, PathBuf};

// Only extensions the configured decoder (rodio's default symphonia
// feature set) can actually play: flac, mp3, mp4/aac, vorbis, wav.
const AUDIO_EXTS: &[&str] = &["mp3", "flac", "ogg", "m4a", "aac", "wav"];

/// Whether `path` has an extension the decoder can play.
pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// List audio files under `dir` (recursive, sorted). Pure filesystem walk —
/// no tag reads — so it is cheap and testable.
pub fn scan_paths(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    // Canonicalized dirs already visited: symlinks to ancestors can't loop us.
    let mut seen = std::collections::HashSet::new();
    if let Ok(c) = dir.canonicalize() {
        seen.insert(c);
    }
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            // Hidden entries are never part of the library: dotfiles are
            // metadata junk (`.DS_Store`, `._*` AppleDouble) or tool state
            // (`.git`, `.Trash`), and "hidden" is a deliberate signal.
            // Skipping them also keeps the filesystem watch consistent —
            // it ignores hidden paths too — and avoids churning a rescan
            // every time Finder touches `.DS_Store`. The scan root itself
            // is always honored: the user chose it explicitly.
            if entry
                .file_name()
                .to_str()
                .map(|n| n.starts_with('.'))
                .unwrap_or(false)
            {
                continue;
            }
            if p.is_dir() {
                if let Ok(c) = p.canonicalize() {
                    if seen.insert(c) {
                        stack.push(p);
                    }
                }
            } else if is_audio(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn base_track(path: &Path) -> Track {
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .replace('_', " ");
    Track {
        id: path.display().to_string(),
        title,
        artist: "Unknown artist".into(),
        album: path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Local files")
            .into(),
        artwork_url: String::new(),
        duration_ms: 0,
    }
}

/// Read tags + duration with lofty; falls back to filename-derived fields.
pub fn tag_track(path: &Path) -> Track {
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::probe::Probe;
    use lofty::tag::Accessor;
    let mut t = base_track(path);
    let Ok(probed) = Probe::open(path).and_then(|p| p.read()) else {
        return t;
    };
    t.duration_ms = probed.properties().duration().as_millis() as u64;
    let tag = probed.primary_tag().or_else(|| probed.first_tag());
    if let Some(tag) = tag {
        if let Some(x) = tag.title() {
            if !x.is_empty() {
                t.title = x.into_owned();
            }
        }
        if let Some(x) = tag.artist() {
            if !x.is_empty() {
                t.artist = x.into_owned();
            }
        }
        if let Some(x) = tag.album() {
            if !x.is_empty() {
                t.album = x.into_owned();
            }
        }
        if let Some(pic) = tag.pictures().first() {
            // Cache artwork bytes next to the app data so the UI can file:// it.
            if let Ok(dir) = std::env::var("NOCTBEAT_ART_DIR") {
                if let Some(out) = write_artwork_cache(Path::new(&dir), pic.data()) {
                    // Plain absolute path: the webview loads it through
                    // Tauri's asset protocol (convertFileSrc), not file://.
                    t.artwork_url = out.display().to_string();
                }
            }
        }
    }
    t
}

fn write_artwork_cache(dir: &Path, data: &[u8]) -> Option<PathBuf> {
    // Album artwork is commonly duplicated across every track. Content-derived
    // names dedupe those copies; the length makes accidental/crafted hash
    // collisions much less useful while remaining dependency-free.
    let name = format!("{:x}-{}.img", fxhash(data), data.len());
    let out = dir.join(name);
    std::fs::create_dir_all(dir).ok()?;
    let correct_len = std::fs::metadata(&out)
        .map(|meta| meta.len() == data.len() as u64)
        .unwrap_or(false);
    if !correct_len {
        std::fs::write(&out, data).ok()?;
    }
    Some(out)
}

fn fxhash(bytes: &[u8]) -> u64 {
    // FNV-1a: deterministic, dependency-free.
    let mut h = 0xcbf29ce484222325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Full scan: paths + tags → queue items.
pub fn scan(dir: &Path) -> Vec<QueueItem> {
    scan_paths(dir)
        .into_iter()
        .map(|p| QueueItem {
            track: tag_track(&p),
            path: p.display().to_string(),
        })
        .collect()
}

struct CachedTrack {
    len: u64,
    modified: Option<std::time::SystemTime>,
    track: Track,
}

const TAG_CACHE_VERSION: u32 = 1;
const MAX_PERSISTED_CACHE_BYTES: u64 = 64 * 1024 * 1024;
// Enough for very large consumer libraries while still bounding resident
// metadata instead of scaling without limit.
const MAX_TAG_CACHE_ENTRIES: usize = 20_000;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTagCache {
    version: u32,
    entries: Vec<PersistedTagEntry>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTagEntry {
    path: String,
    len: u64,
    modified_secs: u64,
    modified_nanos: u32,
    track: Track,
}

fn system_time_parts(time: std::time::SystemTime) -> Option<(u64, u32)> {
    let duration = time.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((duration.as_secs(), duration.subsec_nanos()))
}

fn artwork_in_cache_dir(artwork: &Path, cache_dir: &Path) -> bool {
    artwork.parent() == Some(cache_dir) && artwork.is_file()
}

fn persisted_artwork_usable(artwork_url: &str) -> bool {
    if artwork_url.is_empty() {
        return true;
    }
    // Local tag scanning only produces files inside NOCTBEAT_ART_DIR. Treat
    // persisted URLs/remote paths as poisoned rather than trusting them.
    if artwork_url.contains("://") {
        return false;
    }
    let Ok(dir) = std::env::var("NOCTBEAT_ART_DIR") else {
        return false;
    };
    artwork_in_cache_dir(Path::new(artwork_url), Path::new(&dir))
}

#[derive(Clone, PartialEq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    exists: bool,
}

impl FileStamp {
    fn of(path: &Path) -> Self {
        let meta = std::fs::metadata(path).ok();
        Self {
            len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            exists: meta.is_some(),
        }
    }

    fn cacheable(&self) -> bool {
        self.exists && self.modified.is_some()
    }
}

struct ScanMiss {
    index: usize,
    path: PathBuf,
    stamp: FileStamp,
}

struct ProbedMiss {
    index: usize,
    path: PathBuf,
    stamp: FileStamp,
    cacheable: bool,
    track: Track,
}

fn probe_miss(miss: ScanMiss) -> ProbedMiss {
    let track = tag_track(&miss.path);
    // Do not cache metadata against a file that changed while the probe was
    // queued/running; the next scan must observe it as dirty and read it again.
    let cacheable = miss.stamp.cacheable() && FileStamp::of(&miss.path) == miss.stamp;
    ProbedMiss {
        index: miss.index,
        path: miss.path,
        stamp: miss.stamp,
        cacheable,
        track,
    }
}

fn probe_misses(misses: Vec<ScanMiss>) -> Vec<ProbedMiss> {
    if misses.len() < 8 {
        return misses.into_iter().map(probe_miss).collect();
    }
    // Four probes are enough to hide disk/parse latency without thrashing
    // smaller machines; uncached scans already run off the UI/runtime threads.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(4)
        .min(misses.len());
    if workers == 1 {
        return misses.into_iter().map(probe_miss).collect();
    }
    let mut chunks: Vec<Vec<ScanMiss>> = (0..workers).map(|_| Vec::new()).collect();
    for (i, miss) in misses.into_iter().enumerate() {
        chunks[i % workers].push(miss);
    }
    let mut out = Vec::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in chunks {
            if chunk.is_empty() {
                continue;
            }
            handles
                .push(scope.spawn(move || chunk.into_iter().map(probe_miss).collect::<Vec<_>>()));
        }
        for handle in handles {
            out.extend(
                handle
                    .join()
                    .unwrap_or_else(|_| panic!("library tag probe worker panicked")),
            );
        }
    });
    out
}

/// Metadata-aware tag cache. Walking the library is cheap compared with
/// probing/decoding every audio file; unchanged files reuse their tags while
/// edits invalidate through length + mtime, so repeated artist/album/radio
/// scans stay correct without paying the full scan cost again. The index is
/// LRU-bounded so huge libraries cannot grow resident memory without limit.
pub struct TagCache {
    entries: lru::LruCache<PathBuf, CachedTrack>,
    reads: usize,
    persist_path: Option<PathBuf>,
    persisted_loaded: bool,
    dirty: bool,
}

impl Default for TagCache {
    fn default() -> Self {
        Self {
            entries: lru::LruCache::new(
                std::num::NonZeroUsize::new(MAX_TAG_CACHE_ENTRIES).unwrap(),
            ),
            reads: 0,
            persist_path: None,
            persisted_loaded: false,
            dirty: false,
        }
    }
}

impl TagCache {
    /// Attach a persistent cache file. It is read lazily on first use so
    /// startup does not allocate metadata for users who never scan a library.
    pub fn persistent(path: &Path) -> Self {
        Self {
            persist_path: Some(path.to_path_buf()),
            ..Self::default()
        }
    }

    fn ensure_persisted_loaded(&mut self) {
        if self.persisted_loaded {
            return;
        }
        self.persisted_loaded = true;
        let Some(path) = self.persist_path.clone() else {
            return;
        };
        let too_big = std::fs::metadata(&path)
            .map(|m| m.len() > MAX_PERSISTED_CACHE_BYTES)
            .unwrap_or(false);
        if too_big {
            return;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let Ok(persisted) = serde_json::from_slice::<PersistedTagCache>(&bytes) else {
            return;
        };
        if persisted.version != TAG_CACHE_VERSION {
            return;
        }
        // Cache files written by this version are newest→oldest. Loading in
        // reverse restores that recency; if an oversized legacy file is read,
        // inserting newer entries last naturally evicts the oldest excess.
        for entry in persisted.entries.into_iter().rev() {
            if entry.path.is_empty() {
                continue;
            }
            let modified = std::time::UNIX_EPOCH
                + std::time::Duration::new(entry.modified_secs, entry.modified_nanos);
            self.insert_cached(
                PathBuf::from(entry.path),
                FileStamp {
                    len: entry.len,
                    modified: Some(modified),
                    exists: true,
                },
                entry.track,
            );
        }
        self.dirty = false;
    }

    fn insert_cached(&mut self, path: PathBuf, stamp: FileStamp, track: Track) {
        self.entries.put(
            path,
            CachedTrack {
                len: stamp.len,
                modified: stamp.modified,
                track,
            },
        );
        self.dirty = true;
    }

    fn persist(&mut self) -> std::io::Result<()> {
        let Some(path) = self.persist_path.clone() else {
            return Ok(());
        };
        let entries = self
            .entries
            .iter()
            .filter_map(|(path, cached)| {
                let modified = cached.modified?;
                let (modified_secs, modified_nanos) = system_time_parts(modified)?;
                Some(PersistedTagEntry {
                    path: path.to_str()?.to_string(),
                    len: cached.len,
                    modified_secs,
                    modified_nanos,
                    track: cached.track.clone(),
                })
            })
            .collect::<Vec<_>>();
        let persisted = PersistedTagCache {
            version: TAG_CACHE_VERSION,
            entries,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let data = serde_json::to_vec(&persisted).map_err(std::io::Error::other)?;
        if data.len() as u64 > MAX_PERSISTED_CACHE_BYTES {
            // Extremely large libraries still use the in-memory cache; do not
            // write a file the loader would reject on the next launch.
            self.dirty = false;
            return Ok(());
        }
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&tmp, data)?;
        if let Err(first) = std::fs::rename(&tmp, &path) {
            // Windows filesystems may refuse to replace an existing destination;
            // retrying after removal is less atomic but keeps the cache usable.
            if path.is_file() {
                std::fs::remove_file(&path)?;
                std::fs::rename(&tmp, &path)?;
            } else {
                return Err(first);
            }
        }
        self.dirty = false;
        Ok(())
    }

    fn persist_after_scan(&mut self) {
        // Individual drag/drop or playlist tag reads stay memory-only; scans
        // are the batch point where persistence is worth the disk write.
        if self.dirty {
            let _ = self.persist();
        }
    }

    fn cached_track(&mut self, path: &Path, stamp: &FileStamp) -> Option<Track> {
        // Peek first so stale entries do not become most-recently used.
        let valid = self.entries.peek(path).is_some_and(|cached| {
            cached.len == stamp.len
                && cached.modified == stamp.modified
                && persisted_artwork_usable(&cached.track.artwork_url)
        });
        if !valid {
            return None;
        }
        let hit = self.entries.get(path).map(|cached| cached.track.clone());
        if hit.is_some() && self.entries.len() == MAX_TAG_CACHE_ENTRIES {
            // Hits in a full cache affect the next eviction. Persist that
            // recency after scans even when no entry was added or removed.
            self.dirty = true;
        }
        hit
    }

    /// Tags for one file, re-probing only when its file metadata changed.
    pub fn track(&mut self, path: &Path) -> Track {
        self.ensure_persisted_loaded();
        let stamp = FileStamp::of(path);
        if let Some(track) = self.cached_track(path, &stamp) {
            return track;
        }
        let track = tag_track(path);
        self.reads += 1;
        if stamp.cacheable() && FileStamp::of(path) == stamp {
            self.insert_cached(path.to_path_buf(), stamp, track.clone());
        }
        track
    }

    /// Full scan using cached tags for unchanged files. Entries for files
    /// deleted below this scan root are pruned; tagged files outside the
    /// library (playlists, drag-and-drop) stay cached.
    pub fn scan(&mut self, dir: &Path) -> Vec<QueueItem> {
        self.ensure_persisted_loaded();
        let paths = scan_paths(dir);
        let mut seen = std::collections::HashSet::new();
        let mut tracks: Vec<Option<Track>> = Vec::with_capacity(paths.len());
        let mut misses = Vec::new();
        for (index, path) in paths.iter().enumerate() {
            seen.insert(path.clone());
            let stamp = FileStamp::of(path);
            if let Some(track) = self.cached_track(path, &stamp) {
                tracks.push(Some(track));
            } else {
                tracks.push(None);
                misses.push(ScanMiss {
                    index,
                    path: path.clone(),
                    stamp,
                });
            }
        }

        let probed = probe_misses(misses);
        self.reads += probed.len();
        for miss in probed {
            if miss.cacheable {
                self.insert_cached(miss.path.clone(), miss.stamp, miss.track.clone());
            }
            tracks[miss.index] = Some(miss.track);
        }

        let out = paths
            .into_iter()
            .zip(tracks)
            .map(|(path, track)| QueueItem {
                track: track.unwrap_or_else(|| base_track(&path)),
                path: path.display().to_string(),
            })
            .collect();
        let entries_before = self.entries.len();
        self.entries
            .retain(|p, _| seen.contains(p) || !p.starts_with(dir));
        if self.entries.len() != entries_before {
            self.dirty = true;
        }
        self.persist_after_scan();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"fake").unwrap();
    }

    #[test]
    fn scan_paths_finds_audio_recursively_sorted() {
        let root = std::env::temp_dir().join(format!("noctbeat-lib-{}", std::process::id()));
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        write(&root, "b.mp3");
        write(&root, "a.FLAC");
        write(&root, "skip.txt");
        write(&sub, "c.ogg");
        write(&sub, "cover.png");
        let paths = scan_paths(&root);
        let names: Vec<_> = paths
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["a.FLAC", "b.mp3", "c.ogg"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_paths_skips_hidden_entries() {
        let root = std::env::temp_dir().join(format!("noctbeat-libh-{}", std::process::id()));
        let hidden_dir = root.join(".hidden");
        std::fs::create_dir_all(&hidden_dir).unwrap();
        write(&root, "real.mp3");
        write(&root, ".hidden.mp3");
        write(&root, "._appledouble.mp3");
        write(&hidden_dir, "inside.mp3");
        let paths = scan_paths(&root);
        let names: Vec<_> = paths
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["real.mp3"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_dir_is_empty() {
        assert!(scan_paths(Path::new("/no/such/dir")).is_empty());
    }

    #[test]
    fn base_track_uses_filename() {
        let t = base_track(Path::new("/music/Blue_Skies.mp3"));
        assert_eq!(t.title, "Blue Skies");
        assert_eq!(t.album, "music");
    }

    #[test]
    fn scan_on_plain_files_uses_filename_fallback() {
        let root = std::env::temp_dir().join(format!("noctbeat-scan-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        write(&root, "Track_One.mp3");
        let items = scan(&root);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].track.title, "Track One");
        assert!(!items[0].path.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parallel_scan_preserves_order_and_caches_all_files() {
        let root =
            std::env::temp_dir().join(format!("noctbeat-parallel-scan-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for i in (0..12).rev() {
            write(&root, &format!("track-{i:02}.mp3"));
        }
        let mut cache = TagCache::default();

        let first = cache.scan(&root);
        assert_eq!(first.len(), 12);
        assert_eq!(cache.reads, 12);
        let titles: Vec<_> = first.iter().map(|i| i.track.title.as_str()).collect();
        assert_eq!(titles[0], "track-00");
        assert_eq!(titles[11], "track-11");

        let second = cache.scan(&root);
        assert_eq!(second.len(), 12);
        assert_eq!(cache.reads, 12);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn persistent_cache_survives_recreation_without_reprobing() {
        let root =
            std::env::temp_dir().join(format!("noctbeat-persistent-cache-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        write(&root, "cached.mp3");
        let cache_file = root.join("tag-cache.json");

        {
            let mut cache = TagCache::persistent(&cache_file);
            assert_eq!(cache.scan(&root).len(), 1);
            assert_eq!(cache.reads, 1);
        }
        assert!(cache_file.is_file());
        {
            let mut cache = TagCache::persistent(&cache_file);
            assert_eq!(cache.scan(&root).len(), 1);
            assert_eq!(cache.reads, 0);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_persistent_cache_is_rebuilt() {
        let root =
            std::env::temp_dir().join(format!("noctbeat-corrupt-cache-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        write(&root, "cached.mp3");
        let cache_file = root.join("tag-cache.json");
        std::fs::write(&cache_file, b"not json").unwrap();

        {
            let mut cache = TagCache::persistent(&cache_file);
            assert_eq!(cache.scan(&root).len(), 1);
            assert_eq!(cache.reads, 1);
        }
        {
            let mut cache = TagCache::persistent(&cache_file);
            assert_eq!(cache.scan(&root).len(), 1);
            assert_eq!(cache.reads, 0);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn artwork_cache_deduplicates_identical_bytes() {
        let root = std::env::temp_dir().join(format!("noctbeat-art-dedupe-{}", std::process::id()));
        let art = root.join("art");

        let first = write_artwork_cache(&art, b"same image").unwrap();
        let second = write_artwork_cache(&art, b"same image").unwrap();
        let other = write_artwork_cache(&art, b"other image").unwrap();

        assert_eq!(first, second);
        assert_ne!(first, other);
        assert_eq!(std::fs::read(&first).unwrap(), b"same image");
        assert_eq!(std::fs::read_dir(&art).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_artwork_must_be_an_existing_direct_child_of_art_dir() {
        let root = std::env::temp_dir().join(format!("noctbeat-art-cache-{}", std::process::id()));
        let art = root.join("art");
        std::fs::create_dir_all(&art).unwrap();
        let cover = art.join("cover.img");
        std::fs::write(&cover, b"img").unwrap();
        assert!(artwork_in_cache_dir(&cover, &art));
        assert!(!artwork_in_cache_dir(&root.join("outside.img"), &art));
        assert!(!artwork_in_cache_dir(&art.join("missing.img"), &art));
        let nested = art.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let nested_cover = nested.join("cover.img");
        std::fs::write(&nested_cover, b"img").unwrap();
        assert!(!artwork_in_cache_dir(&nested_cover, &art));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn probe_rejects_cache_when_file_changes_while_waiting() {
        let root = std::env::temp_dir().join(format!("noctbeat-probe-race-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("race.mp3");
        std::fs::write(&file, b"fake").unwrap();
        let stamp = FileStamp::of(&file);
        std::fs::write(&file, b"changed").unwrap();

        let probed = probe_miss(ScanMiss {
            index: 0,
            path: file.clone(),
            stamp,
        });
        assert!(!probed.cacheable);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tag_cache_reuses_unchanged_files_and_invalidates_changes() {
        let root = std::env::temp_dir().join(format!("noctbeat-tag-cache-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("cache-me.mp3");
        std::fs::write(&file, b"fake").unwrap();
        let mut cache = TagCache::default();

        assert_eq!(cache.scan(&root).len(), 1);
        assert_eq!(cache.reads, 1);
        assert_eq!(cache.scan(&root).len(), 1);
        assert_eq!(cache.reads, 1);

        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"more")
            .unwrap();
        assert_eq!(cache.scan(&root).len(), 1);
        assert_eq!(cache.reads, 2);

        std::fs::remove_file(&file).unwrap();
        assert!(cache.scan(&root).is_empty());
        assert!(cache.entries.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn test_stamp() -> FileStamp {
        FileStamp {
            len: 1,
            modified: Some(std::time::UNIX_EPOCH),
            exists: true,
        }
    }

    fn test_track(title: &str) -> Track {
        Track {
            id: title.into(),
            title: title.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            artwork_url: String::new(),
            duration_ms: 1_000,
        }
    }

    #[test]
    fn tag_cache_evicts_oldest_entries_at_the_memory_cap() {
        let mut cache = TagCache::default();
        for i in 0..(MAX_TAG_CACHE_ENTRIES + 2) {
            cache.insert_cached(
                PathBuf::from(format!("/music/{i:05}.mp3")),
                test_stamp(),
                test_track(&format!("Track {i}")),
            );
        }

        assert_eq!(cache.entries.len(), MAX_TAG_CACHE_ENTRIES);
        assert!(!cache.entries.contains(Path::new("/music/00000.mp3")));
        assert!(!cache.entries.contains(Path::new("/music/00001.mp3")));
        assert!(cache.entries.contains(Path::new("/music/00002.mp3")));
        assert!(cache.entries.contains(Path::new("/music/20001.mp3")));
    }

    #[test]
    fn tag_cache_hit_makes_entry_most_recently_used() {
        let mut cache = TagCache::default();
        for i in 0..MAX_TAG_CACHE_ENTRIES {
            cache.insert_cached(
                PathBuf::from(format!("/music/{i:05}.mp3")),
                test_stamp(),
                test_track(&format!("Track {i}")),
            );
        }
        let first = PathBuf::from("/music/00000.mp3");
        assert!(cache.cached_track(&first, &test_stamp()).is_some());

        cache.insert_cached(
            PathBuf::from("/music/new.mp3"),
            test_stamp(),
            test_track("New"),
        );

        assert!(cache.entries.contains(&first));
        assert!(!cache.entries.contains(Path::new("/music/00001.mp3")));
        assert_eq!(cache.entries.len(), MAX_TAG_CACHE_ENTRIES);
    }

    #[test]
    fn persistent_cache_preserves_lru_order() {
        let root = std::env::temp_dir().join(format!("noctbeat-lru-cache-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let cache_file = root.join("tag-cache.json");
        let first = PathBuf::from("/music/00000.mp3");

        {
            let mut cache = TagCache::persistent(&cache_file);
            for i in 0..MAX_TAG_CACHE_ENTRIES {
                cache.insert_cached(
                    PathBuf::from(format!("/music/{i:05}.mp3")),
                    test_stamp(),
                    test_track(&format!("Track {i}")),
                );
            }
            cache.persist().unwrap();
        }
        {
            let mut cache = TagCache::persistent(&cache_file);
            cache.ensure_persisted_loaded();
            assert!(cache.cached_track(&first, &test_stamp()).is_some());
            cache.persist_after_scan();
        }
        {
            let mut cache = TagCache::persistent(&cache_file);
            cache.ensure_persisted_loaded();
            cache.insert_cached(
                PathBuf::from("/music/new.mp3"),
                test_stamp(),
                test_track("New"),
            );
            assert!(cache.entries.contains(&first));
            assert!(!cache.entries.contains(Path::new("/music/00001.mp3")));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
