//! Watches the vault folder and reports "something worth syncing changed", debounced (PRD §6.5 Realtime).

use super::path::{is_excluded, RelPath};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The callback fires at the latest this many debounce periods after the first change of a burst.
const MAX_WAIT_FACTOR: u32 = 5;

/// Dropping it stops the watcher and its callbacks.
pub struct VaultWatch {
    stopped: Arc<AtomicBool>,
    _watcher: RecommendedWatcher,
}

impl Drop for VaultWatch {
    fn drop(&mut self) {
        // A callback already waiting out its debounce must not fire after the owner let go.
        self.stopped.store(true, Ordering::SeqCst);
    }
}

/// True when the path is outside the vault, not a syncable name, or excluded (dot-files, `.obsidian`, temp files).
fn ignored(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(rel) = roots.iter().find_map(|r| path.strip_prefix(r).ok()) else { return true };
    match rel.to_str().map(RelPath::parse) {
        Some(Ok(rel)) => is_excluded(&rel),
        _ => true,
    }
}

fn relevant(ev: &Event, roots: &[PathBuf]) -> bool {
    if matches!(ev.kind, EventKind::Access(_)) {
        return false;
    }
    // An event without paths (a rescan hint) cannot be ruled out.
    ev.paths.is_empty() || ev.paths.iter().any(|p| !ignored(p, roots))
}

/// Calls `on_change` once after `debounce` of quiet following changes to any non-excluded file under `root`.
pub fn watch(root: &Path, debounce: Duration, on_change: impl Fn() + Send + Sync + 'static) -> Result<VaultWatch, String> {
    // The system reports real paths (/var is /private/var), so match against both spellings of the root.
    let canonical = root.canonicalize().map_err(|e| format!("watch {}: {e}", root.display()))?;
    let roots = vec![canonical.clone(), root.to_path_buf()];
    let (tx, rx) = channel::<()>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if res.is_ok_and(|ev| relevant(&ev, &roots)) {
            let _ = tx.send(());
        }
    })
    .map_err(|e| format!("watch: {e}"))?;
    watcher.watch(&canonical, RecursiveMode::Recursive).map_err(|e| format!("watch: {e}"))?;

    let stopped = Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    std::thread::Builder::new()
        .name("vault-watch".into())
        .spawn(move || {
            // The sender lives in the watcher: dropping the watcher disconnects the channel and ends this thread.
            while rx.recv().is_ok() {
                // A file that is written without a pause would otherwise postpone the callback forever.
                let first = Instant::now();
                loop {
                    let wait = debounce.min((debounce * MAX_WAIT_FACTOR).saturating_sub(first.elapsed()));
                    if wait.is_zero() {
                        break;
                    }
                    match rx.recv_timeout(wait) {
                        Ok(()) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                on_change();
            }
        })
        .map_err(|e| format!("watch thread: {e}"))?;
    Ok(VaultWatch { stopped, _watcher: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    const DEBOUNCE: Duration = Duration::from_millis(100);
    /// Longer than the debounce plus the file-event delivery delay, so a second callback would show up inside it.
    const QUIET: Duration = Duration::from_millis(600);

    struct Rig {
        dir: tempfile::TempDir,
        count: Arc<AtomicUsize>,
        watch: Option<VaultWatch>,
    }

    impl Rig {
        /// A vault with a note and an `.obsidian` folder, watched, with start-up noise already drained.
        fn start() -> Rig {
            Rig::start_with(DEBOUNCE)
        }

        fn start_with(debounce: Duration) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("vault");
            fs::create_dir_all(root.join(".obsidian")).unwrap();
            fs::create_dir_all(root.join("notes")).unwrap();
            fs::write(root.join("notes/a.md"), "one").unwrap();
            fs::write(root.join(".obsidian/app.json"), "{}").unwrap();
            let count = Arc::new(AtomicUsize::new(0));
            let c = count.clone();
            let watch = watch(&root, debounce, move || {
                c.fetch_add(1, Ordering::SeqCst);
            })
            .expect("watch starts");
            let rig = Rig { dir, count, watch: Some(watch) };
            rig.drain();
            rig
        }

        fn root(&self) -> std::path::PathBuf {
            self.dir.path().join("vault")
        }

        fn n(&self) -> usize {
            self.count.load(Ordering::SeqCst)
        }

        /// Waits until the count has not moved for `QUIET` (bounded), then zeroes it.
        fn drain(&self) {
            let end = Instant::now() + Duration::from_secs(10);
            let mut last = (self.n(), Instant::now());
            while Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
                if self.n() != last.0 {
                    last = (self.n(), Instant::now());
                } else if last.1.elapsed() >= QUIET {
                    break;
                }
            }
            self.count.store(0, Ordering::SeqCst);
        }

        fn wait_for(&self, want: usize) {
            let end = Instant::now() + Duration::from_secs(10);
            while self.n() < want {
                assert!(Instant::now() < end, "timed out waiting for callback #{want}; got {}", self.n());
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// The count stays exactly `want` for `QUIET`.
        fn stays(&self, want: usize) {
            let end = Instant::now() + QUIET;
            while Instant::now() < end {
                assert_eq!(self.n(), want, "unexpected extra or early callback");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// A note edit must still fire after the changes under test: the watcher is alive and they did not merge into it.
        fn positive_control(&self, want: usize) {
            fs::write(self.root().join("notes/control.md"), "control").unwrap();
            self.wait_for(want);
            self.stays(want);
        }
    }

    #[test]
    fn note_change_fires_once() {
        let r = Rig::start();
        fs::write(r.root().join("notes/a.md"), "two").unwrap();
        r.wait_for(1);
        r.stays(1);
        fs::write(r.root().join("notes/new.md"), "created").unwrap();
        r.wait_for(2);
        r.stays(2);
        fs::remove_file(r.root().join("notes/new.md")).unwrap();
        r.wait_for(3);
        r.stays(3);
    }

    #[test]
    fn burst_fires_once() {
        let r = Rig::start();
        for i in 0..30 {
            fs::write(r.root().join("notes/a.md"), format!("edit {i}")).unwrap();
            fs::write(r.root().join(format!("notes/n{}.md", i % 5)), "x").unwrap();
        }
        r.wait_for(1);
        r.stays(1);
    }

    #[test]
    fn obsidian_and_dotfile_changes_do_not_fire() {
        let r = Rig::start();
        let root = r.root();
        fs::write(root.join(".obsidian/workspace.json"), "{}").unwrap();
        fs::write(root.join(".obsidian/app.json"), "{\"a\":1}").unwrap();
        fs::write(root.join(".hidden.md"), "h").unwrap();
        fs::create_dir_all(root.join("notes/.trash")).unwrap();
        fs::write(root.join("notes/.trash/old.md"), "t").unwrap();
        fs::write(root.join("notes/.DS_Store"), "d").unwrap();
        fs::remove_file(root.join(".hidden.md")).unwrap();
        r.stays(0);
        r.positive_control(1);
    }

    #[test]
    fn temp_sync_files_do_not_fire() {
        let r = Rig::start();
        let root = r.root();
        fs::write(root.join(".muya-sync-ab12cd.tmp"), "half").unwrap();
        fs::write(root.join("notes/.muya-sync-ef34ab.tmp"), "half").unwrap();
        fs::write(root.join("notes/.muya-sync-ef34ab.tmp"), "half written file").unwrap();
        fs::remove_file(root.join(".muya-sync-ab12cd.tmp")).unwrap();
        r.stays(0);
        r.positive_control(1);
    }

    #[test]
    fn drop_stops_callbacks() {
        let mut r = Rig::start();
        fs::write(r.root().join("notes/a.md"), "before drop").unwrap();
        r.wait_for(1);
        r.stays(1);
        r.watch = None;
        fs::write(r.root().join("notes/a.md"), "after drop").unwrap();
        r.stays(1);
    }

    #[test]
    fn drop_cancels_a_pending_callback() {
        // A 2 s debounce leaves a window that the event is certainly delivered in and the callback is not yet due.
        let mut r = Rig::start_with(Duration::from_secs(2));
        fs::write(r.root().join("notes/a.md"), "pending at drop").unwrap();
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(r.n(), 0, "the callback is still waiting out its debounce");
        r.watch = None;
        std::thread::sleep(Duration::from_millis(2600));
        assert_eq!(r.n(), 0, "a dropped watch must not fire a callback that was already pending");
    }

    #[test]
    fn watching_a_missing_folder_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(watch(&d.path().join("nope"), DEBOUNCE, || {}).is_err());
    }

    #[test]
    fn continuous_writes_still_fire_within_max_wait() {
        let r = Rig::start();
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (stop, note) = (stop.clone(), r.root().join("notes/a.md"));
            std::thread::spawn(move || {
                let mut i = 0u32;
                // Writes arrive every 20 ms, always sooner than the debounce: silence never comes.
                while !stop.load(Ordering::SeqCst) {
                    fs::write(&note, format!("edit {i}")).unwrap();
                    i += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        let end = Instant::now() + Duration::from_secs(4);
        while r.n() == 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let fired = r.n();
        stop.store(true, Ordering::SeqCst);
        writer.join().unwrap();
        assert!(fired >= 1, "a file written without a pause must still sync");
    }
}
