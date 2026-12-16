//! Library folder watching: when audio files appear, change or disappear
//! under the configured music dir, rescan in the background and emit the
//! `library` event so library browsers (home mixes, artist pages) refresh.
//!
//! The watch NEVER touches the play queue: queue membership is a user
//! choice, and rewriting it because a file changed on disk would clobber
//! in-progress listening. Files that vanish keep their queue row until the
//! user replaces it (playback already reports them missing).

use crate::{scan_library_cached, AppState};
use noctbeat_core::library::is_audio;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};
use tauri::Manager;

/// Quiet period without relevant events before a rescan fires. Short
/// enough to feel live, long enough that a batch copy of an album lands
/// in a single scan.
const DEBOUNCE: Duration = Duration::from_millis(1500);
/// A continuous event storm (e.g. rsync of a large tree) must not starve
/// the rescan forever: after this much activity the scan fires anyway.
const MAX_WAIT: Duration = Duration::from_secs(15);
/// Idle cadence for re-checking whether this watcher was superseded.
const IDLE_CHECK: Duration = Duration::from_secs(2);

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Whether a changed path is worth a rescan. Audio files always are;
/// anything that is — or plausibly was — a *directory* must be too:
/// moving an album folder in or out of the library reports the folder
/// path on Linux, never its tracks. A moved-away or deleted folder no
/// longer exists on disk, so the fallback treats extensionless,
/// non-hidden names as candidates: the cost of a rare false positive
/// (an extensionless file) is one incremental, cached rescan, while the
/// cost of a miss is a silently stale library. Hidden names are skipped
/// — they are never album folders and scan ignores them anyway.
fn path_relevant(path: &Path) -> bool {
    if is_audio(path) {
        return true;
    }
    if path.is_dir() {
        return true;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    !name.starts_with('.') && path.extension().is_none()
}

/// Whether any path in a notify event is worth a rescan. Pure apart from
/// the directory stat — the event loop's trigger condition.
fn event_relevant(ev: &notify::Event) -> bool {
    // Access events (open/read/close) are pure observation — inotify
    // includes IN_OPEN in notify's default mask, and the rescan itself
    // opens every directory and audio file it reads. Counting them would
    // self-trigger the watcher forever; real content changes always
    // arrive as create/remove/modify/rename instead.
    if matches!(ev.kind, notify::EventKind::Access(_)) {
        return false;
    }
    ev.paths.iter().any(|p| path_relevant(p))
}

/// Reconcile the watcher with the currently configured music dir. Every
/// call bumps a generation — older watcher threads notice within
/// IDLE_CHECK and exit — so moving the music dir never stacks watchers,
/// and clearing it stops watching entirely instead of listening to a
/// stale tree forever.
pub(crate) fn sync(app: &tauri::AppHandle) {
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let state = app.state::<AppState>();
    let dir = crate::resolve_music_dir(&state, None);
    let Ok(dir) = dir else {
        return;
    };
    let root = Path::new(&dir);
    if !root.is_dir() {
        return;
    }
    let root = root.to_path_buf();
    let app = app.clone();
    std::thread::spawn(move || watch_loop(app, root, gen));
}

fn watch_loop(app: tauri::AppHandle, root: PathBuf, gen: u64) {
    run_watcher(&root, &|| GENERATION.load(Ordering::SeqCst) != gen, || {
        let state = app.state::<AppState>();
        let items = scan_library_cached(&state, &root.display().to_string());
        use tauri::Emitter;
        let _ = app.emit("library", items.len());
    });
}

/// Watch `root` recursively; after any debounced batch of audio-touching
/// filesystem events call `scan`. `stopped` is polled at the idle cadence —
/// returning true exits the loop (and drops the OS watcher). Separated from
/// the app glue so integration tests can drive it with real files.
fn run_watcher(root: &Path, stopped: &dyn Fn() -> bool, scan: impl Fn()) {
    let (tx, rx) = channel();
    let mut watcher =
        match notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
            // Errors (overflow, permission) still mean "something changed":
            // forwarding them as an empty event keeps the rescan trigger
            // conservative rather than blind.
            let _ = tx.send(res.ok());
        }) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("library watch unsupported on {root:?}: {e}");
                return;
            }
        };
    use notify::Watcher;
    if let Err(e) = watcher.watch(root, notify::RecursiveMode::Recursive) {
        eprintln!("library watch failed on {root:?}: {e}");
        return;
    }

    loop {
        if stopped() {
            return;
        }
        let first = match rx.recv_timeout(IDLE_CHECK) {
            Ok(ev) => ev,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if !first.as_ref().map(event_relevant).unwrap_or(true) {
            continue;
        }
        // Debounce: fire once no *audio* event has arrived for DEBOUNCE.
        // Irrelevant events (cover art, tmp files) neither extend nor reset
        // the quiet window; the cap keeps an endless copy storm from
        // postponing the scan forever.
        let started = Instant::now();
        let mut last_relevant = started;
        loop {
            match rx.recv_timeout(DEBOUNCE) {
                Ok(ev) => {
                    if ev.as_ref().map(event_relevant).unwrap_or(true) {
                        last_relevant = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if last_relevant.elapsed() >= DEBOUNCE || started.elapsed() >= MAX_WAIT {
                break;
            }
        }
        if stopped() {
            return;
        }
        scan();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn audio_and_folder_paths_are_relevant() {
        // Audio by extension, regardless of existence.
        assert!(path_relevant(Path::new("/music/new song.mp3")));
        assert!(path_relevant(Path::new("/music/FLAC.FLAC")));
        // Existing directories count even without an audio extension —
        // moving an album folder reports the folder, not its tracks.
        let tmp = std::env::temp_dir();
        assert!(path_relevant(&tmp));
        // Extensionless non-hidden names may be moved-away/deleted folders.
        assert!(path_relevant(Path::new("/music/Moved Album")));
        // Ordinary files with an extension are irrelevant, as are hidden
        // names — neither affects the audio listing.
        assert!(!path_relevant(Path::new("/music/cover.jpg")));
        assert!(!path_relevant(Path::new("/music/notes.txt")));
        assert!(!path_relevant(Path::new("/music/.DS_Store")));
        assert!(!path_relevant(Path::new("/music/.hidden")));
    }

    #[test]
    fn access_events_are_irrelevant_create_is_relevant() {
        use notify::event::{AccessKind, AccessMode, CreateKind};
        use notify::EventKind;
        let open = notify::Event::new(EventKind::Access(AccessKind::Open(AccessMode::Any)))
            .add_path(std::path::PathBuf::from("/music/a.mp3"));
        assert!(!event_relevant(&open));
        let close_write = notify::Event::new(EventKind::Access(AccessKind::Close(
            notify::event::AccessMode::Write,
        )))
        .add_path(std::path::PathBuf::from("/music/a.mp3"));
        assert!(!event_relevant(&close_write));
        let create = notify::Event::new(EventKind::Create(CreateKind::File))
            .add_path(std::path::PathBuf::from("/music/a.mp3"));
        assert!(event_relevant(&create));
        let noise = notify::Event::new(EventKind::Create(CreateKind::File))
            .add_path(std::path::PathBuf::from("/music/notes.txt"));
        assert!(!event_relevant(&noise));
    }

    /// Real end-to-end watcher behaviour over real files: noise is ignored,
    /// audio drops fire one debounced scan, and later batches fire again.
    /// Timings are generous because inotify/fsevent delivery latency varies
    /// across platforms and CI load.
    #[test]
    fn watcher_scans_on_audio_changes_only() {
        let root = std::env::temp_dir().join(format!(
            "noctbeat-watch-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let scans = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let scans2 = scans.clone();
        let stop2 = stop.clone();
        let root2 = root.clone();
        let root3 = root.clone();
        let handle = std::thread::spawn(move || {
            run_watcher(&root2, &move || stop2.load(Ordering::SeqCst), move || {
                scans2.fetch_add(1, Ordering::SeqCst);
                // Mirror what the real scan does — walk the tree opening
                // directories and reading files — so access events feeding
                // back into the watcher would loop forever and blow the
                // scan count up. The stability assertion below catches that.
                if let Ok(rd) = std::fs::read_dir(&root3) {
                    for e in rd.flatten() {
                        let _ = std::fs::read(e.path());
                    }
                }
            });
        });
        // Let the OS watcher install before writing anything.
        std::thread::sleep(Duration::from_millis(600));

        let count = || scans.load(Ordering::SeqCst);
        let wait_for = |target: u64, budget: Duration| {
            let deadline = Instant::now() + budget;
            while Instant::now() < deadline {
                if count() >= target {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        };

        // Non-audio noise must not scan.
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        std::fs::write(root.join("cover.jpg"), "x").unwrap();
        assert!(
            !wait_for(1, Duration::from_millis(2200)),
            "non-audio files triggered a scan"
        );

        // A batch of audio files coalesces into at least one scan.
        std::fs::write(root.join("a.mp3"), "x").unwrap();
        std::fs::write(root.join("b.flac"), "x").unwrap();
        assert!(
            wait_for(1, Duration::from_secs(6)),
            "audio drop did not trigger a scan"
        );

        // A later batch fires again — the loop does not stop after one scan.
        std::fs::write(root.join("c.m4a"), "x").unwrap();
        assert!(
            wait_for(2, Duration::from_secs(6)),
            "later audio batch did not trigger another scan"
        );

        // Moving an album folder into the library reports the *folder* path,
        // never its tracks — the scan must still fire.
        let outside = root.with_file_name(format!(
            "{}-outside",
            root.file_name().and_then(|n| n.to_str()).unwrap_or("w")
        ));
        std::fs::create_dir_all(outside.join("Album")).unwrap();
        std::fs::write(outside.join("Album").join("song.mp3"), "x").unwrap();
        std::fs::rename(outside.join("Album"), root.join("Album")).unwrap();
        assert!(
            wait_for(3, Duration::from_secs(6)),
            "moving an album folder in did not trigger a scan"
        );

        // Moving it back out must fire too — the folder no longer exists
        // at the reported path, so this exercises the extensionless fallback.
        std::fs::rename(root.join("Album"), outside.join("Album")).unwrap();
        assert!(
            wait_for(4, Duration::from_secs(6)),
            "moving an album folder out did not trigger a scan"
        );
        let _ = std::fs::remove_dir_all(&outside);

        // Access events from the scans' own IO must not feed back: after
        // the last scan the count stays stable instead of looping.
        std::thread::sleep(Duration::from_millis(4200));
        assert_eq!(
            count(),
            4,
            "scan count kept growing — the watcher is self-triggering"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = handle.join();
        let _ = std::fs::remove_dir_all(&root);
    }
}
