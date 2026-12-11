//! Folder access probe (PRD folder-access): lists one of the three macOS-protected folders of the account's home so
//! the calling process is the one macOS holds accountable and asks. Shared by `muya-ptyd` and `muyad`.
//!
//! Safety by construction: the folder paths come from the passwd home and a fixed name table (a client never names a
//! path), a process whose `$HOME` is not the passwd home is not a real install and answers `Skipped` without any
//! filesystem call, and the only prober a daemon uses in a test or e2e build is [`inert_prober`].

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long one probe may wait for the macOS dialog before it reports [`ProbeStatus::Interrupted`].
pub const PROBE_DEADLINE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeStatus {
    Granted,
    Denied,
    Missing,
    Error,
    Skipped,
    Interrupted,
}

impl ProbeStatus {
    /// The wire word (`muya_proto::PROBE_STATUSES`).
    pub fn as_str(self) -> &'static str {
        match self {
            ProbeStatus::Granted => "granted",
            ProbeStatus::Denied => "denied",
            ProbeStatus::Missing => "missing",
            ProbeStatus::Error => "error",
            ProbeStatus::Skipped => "skipped",
            ProbeStatus::Interrupted => "interrupted",
        }
    }
}

/// Listing worked -> granted; EPERM/EACCES -> denied; ENOENT -> missing; anything else -> error.
pub fn classify(r: &io::Result<()>) -> ProbeStatus {
    match r {
        Ok(()) => ProbeStatus::Granted,
        Err(e) => match e.raw_os_error() {
            Some(libc::EPERM) | Some(libc::EACCES) => ProbeStatus::Denied,
            Some(libc::ENOENT) => ProbeStatus::Missing,
            _ => ProbeStatus::Error,
        },
    }
}

/// The directory a folder name stands for under `home`; `None` for any other name.
pub fn folder_dir(home: &Path, folder: &str) -> Option<PathBuf> {
    let leaf = match folder {
        "documents" => "Documents",
        "desktop" => "Desktop",
        "downloads" => "Downloads",
        _ => return None,
    };
    Some(home.join(leaf))
}

/// Opens the folder itself and reads at most one entry; nothing below it is read or kept.
pub fn list_dir(path: &Path) -> io::Result<()> {
    std::fs::read_dir(path)?.next().transpose().map(|_| ())
}

/// True when `$HOME` and the passwd home are the same directory (after resolving symlinks, never a prefix test).
pub fn home_is_passwd_home(home: Option<&std::ffi::OsStr>, passwd: Option<&Path>) -> bool {
    let (Some(home), Some(passwd)) = (home.filter(|h| !h.is_empty()), passwd) else { return false };
    let home = Path::new(home);
    if !home.is_absolute() {
        return false;
    }
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect());
    norm(home) == norm(passwd)
}

/// This process is a real install: its `$HOME` is the account's passwd home.
pub fn real_install() -> bool {
    home_is_passwd_home(std::env::var_os("HOME").as_deref(), crate::passwd_home().as_deref())
}

/// A prober takes a folder name and returns its status; it may block for as long as the macOS dialog is up.
pub type ProbeFn = Arc<dyn Fn(&str) -> ProbeStatus + Send + Sync>;
pub type Lister = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// The gate in one place: not a real install -> `Skipped` and `list` is never called; a real one lists
/// `<passwd home>/<Folder>` exactly once per call.
pub fn make_prober(
    real: impl Fn() -> bool + Send + Sync + 'static,
    passwd: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
    list: Lister,
) -> ProbeFn {
    Arc::new(move |folder| {
        let Some(dir_of) = (if real() { passwd() } else { None }) else {
            return ProbeStatus::Skipped;
        };
        match folder_dir(&dir_of, folder) {
            Some(dir) => classify(&list(&dir)),
            None => ProbeStatus::Error,
        }
    })
}

/// What a release daemon uses: the real gate, the real passwd home, the real listing.
pub fn production_prober() -> ProbeFn {
    make_prober(real_install, crate::passwd_home, Arc::new(|p| list_dir(p)))
}

/// What a test or e2e daemon uses unless a test injects another: no filesystem call at all.
pub fn inert_prober() -> ProbeFn {
    Arc::new(|_| ProbeStatus::Skipped)
}

struct Slot {
    started: Instant,
    state: Mutex<Option<ProbeStatus>>,
    cv: Condvar,
}

/// One probe per folder in flight per process; a second request joins it. The probe runs on its own thread and a
/// caller waits at most `deadline`, so a stuck listing (dialog left open) never stalls the caller.
pub struct FolderProbes {
    prober: ProbeFn,
    deadline: Duration,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
}

impl FolderProbes {
    pub fn new(prober: ProbeFn, deadline: Duration) -> Self {
        Self { prober, deadline, slots: Mutex::new(HashMap::new()) }
    }

    /// Blocks until the folder is answered or the deadline passes (`Interrupted`; the listing may still finish and
    /// macOS records the answer, and a later call then joins or reads that result).
    pub fn probe(self: &Arc<Self>, folder: &str) -> ProbeStatus {
        let now = Instant::now();
        let slot = {
            let mut slots = self.slots.lock().unwrap();
            match slots.get(folder) {
                Some(s) => s.clone(),
                None => {
                    let slot = Arc::new(Slot { started: now, state: Mutex::new(None), cv: Condvar::new() });
                    slots.insert(folder.to_owned(), slot.clone());
                    let (this, name, s) = (self.clone(), folder.to_owned(), slot.clone());
                    std::thread::spawn(move || {
                        let st = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (this.prober)(&name))).unwrap_or(ProbeStatus::Error);
                        let mut slots = this.slots.lock().unwrap();
                        if slots.get(&name).is_some_and(|c| Arc::ptr_eq(c, &s)) {
                            slots.remove(&name);
                        }
                        drop(slots);
                        *s.state.lock().unwrap() = Some(st);
                        s.cv.notify_all();
                    });
                    slot
                }
            }
        };
        // A joiner shares the first caller's deadline; one that joins an already expired slot gets a fresh window.
        let end = if slot.started + self.deadline > now { slot.started + self.deadline } else { now + self.deadline };
        let mut st = slot.state.lock().unwrap();
        loop {
            if let Some(r) = *st {
                return r;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return ProbeStatus::Interrupted;
            }
            st = slot.cv.wait_timeout(st, left).unwrap().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn err(code: i32) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(code))
    }

    /// AC3
    #[test]
    fn classifier_maps_errno_to_status() {
        assert_eq!(classify(&Ok(())), ProbeStatus::Granted);
        assert_eq!(classify(&err(libc::EPERM)), ProbeStatus::Denied);
        assert_eq!(classify(&err(libc::EACCES)), ProbeStatus::Denied);
        assert_eq!(classify(&err(libc::ENOENT)), ProbeStatus::Missing);
        assert_eq!(classify(&err(libc::EIO)), ProbeStatus::Error);
        assert_eq!(classify(&Err(io::Error::other("no errno"))), ProbeStatus::Error);
    }

    #[test]
    fn only_the_three_names_map_to_paths_and_statuses_use_the_wire_words() {
        let h = Path::new("/h");
        assert_eq!(folder_dir(h, "documents"), Some(PathBuf::from("/h/Documents")));
        assert_eq!(folder_dir(h, "desktop"), Some(PathBuf::from("/h/Desktop")));
        assert_eq!(folder_dir(h, "downloads"), Some(PathBuf::from("/h/Downloads")));
        for bad in ["", "Documents", "../etc", "documents/x", "library"] {
            assert_eq!(folder_dir(h, bad), None, "{bad}");
        }
        let all = [ProbeStatus::Granted, ProbeStatus::Denied, ProbeStatus::Missing, ProbeStatus::Error, ProbeStatus::Skipped, ProbeStatus::Interrupted];
        assert_eq!(all.map(ProbeStatus::as_str), muya_proto_statuses());
    }

    fn muya_proto_statuses() -> [&'static str; 6] {
        ["granted", "denied", "missing", "error", "skipped", "interrupted"]
    }

    fn counting() -> (Lister, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        (Arc::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }), n)
    }

    /// AC4: not a real install -> skipped and zero listing calls; a real one -> exactly one, on the passwd home.
    #[test]
    fn gate_skips_outside_a_real_install_and_calls_once_inside() {
        let (list, n) = counting();
        let off = make_prober(|| false, || Some(PathBuf::from("/h")), list);
        assert_eq!(off("documents"), ProbeStatus::Skipped);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        let (list, n) = counting();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let list2: Lister = Arc::new(move |p| {
            s.lock().unwrap().push(p.to_owned());
            list(p)
        });
        let on = make_prober(|| true, || Some(PathBuf::from("/h")), list2);
        assert_eq!(on("desktop"), ProbeStatus::Granted);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert_eq!(*seen.lock().unwrap(), vec![PathBuf::from("/h/Desktop")]);
        assert_eq!(on("nope"), ProbeStatus::Error);
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn real_install_is_passwd_home_equality() {
        let pw = std::env::temp_dir();
        assert!(home_is_passwd_home(Some(pw.as_os_str()), Some(&pw)));
        assert!(!home_is_passwd_home(Some(std::ffi::OsStr::new("/nonexistent-muya-home")), Some(&pw)));
        assert!(!home_is_passwd_home(None, Some(&pw)));
        assert!(!home_is_passwd_home(Some(std::ffi::OsStr::new("")), Some(&pw)));
        assert!(!home_is_passwd_home(Some(std::ffi::OsStr::new("rel")), Some(&pw)));
        assert!(!home_is_passwd_home(Some(pw.as_os_str()), None));
    }

    /// AC30: past the deadline a blocked probe answers `interrupted`, and a joined request returns too.
    #[test]
    fn deadline_interrupts_and_a_joined_request_does_not_block() {
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (r, c) = (release.clone(), calls.clone());
        let blocked: ProbeFn = Arc::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            let mut g = r.0.lock().unwrap();
            while !*g {
                g = r.1.wait(g).unwrap();
            }
            ProbeStatus::Granted
        });
        let probes = Arc::new(FolderProbes::new(blocked, Duration::from_millis(300)));
        let t0 = Instant::now();
        let p = probes.clone();
        let first = std::thread::spawn(move || p.probe("documents"));
        std::thread::sleep(Duration::from_millis(100));
        let joined = probes.probe("documents");
        assert_eq!(joined, ProbeStatus::Interrupted);
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert_eq!(first.join().unwrap(), ProbeStatus::Interrupted);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the joined request did not start a second listing");
        // The listing finishing later is picked up by the next request (no new listing while it was in flight).
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(probes.probe("documents"), ProbeStatus::Granted);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn two_callers_share_one_listing_and_one_result() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let slow: ProbeFn = Arc::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            ProbeStatus::Denied
        });
        let probes = Arc::new(FolderProbes::new(slow, Duration::from_secs(5)));
        let p = probes.clone();
        let a = std::thread::spawn(move || p.probe("desktop"));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(probes.probe("desktop"), ProbeStatus::Denied);
        assert_eq!(a.join().unwrap(), ProbeStatus::Denied);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// AC27 (peer part): the inert prober never lists; an injected one is called.
    #[test]
    fn inert_prober_makes_no_call_with_the_real_home_while_an_injected_one_does() {
        let (list, n) = counting();
        let _unused_list = list.clone();
        assert_eq!(inert_prober()("documents"), ProbeStatus::Skipped);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        let injected = make_prober(|| true, || Some(PathBuf::from("/h")), list);
        assert_eq!(injected("documents"), ProbeStatus::Granted);
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }
}
