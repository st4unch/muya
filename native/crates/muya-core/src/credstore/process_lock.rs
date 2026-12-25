//! One writer of the vault at a time, across processes: a POSIX record lock on a file of its own, as the schedules use.
//! A record lock does not exclude two threads of one process, and closing any descriptor of the file drops it, so a list of
//! the paths held here does that part and nothing else may open the lock file.

use super::files;
use std::collections::HashSet;
use std::io::Error;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub(super) const WAIT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(20);
pub(super) const BUSY: &str = "The Password Store file is in use by another copy of Muya, so nothing was changed. Try again in a moment.";

static HELD: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<HashSet<PathBuf>>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The path is free again when this is dropped, also after a panic.
struct Claim(PathBuf);

impl Claim {
    fn new(path: PathBuf) -> Option<Self> {
        // Only a claim that was granted is built: the drop of another one would take the holder's away, and `held()` again.
        let fresh = held().get_or_insert_default().insert(path.clone());
        fresh.then(|| Self(path))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        held().get_or_insert_default().remove(&self.0);
    }
}

pub(super) struct ProcessLock {
    /// `None`: the file system has no record locks. Declared before the claim, so that it is closed first.
    record: Option<std::fs::File>,
    claim: Claim,
}

impl ProcessLock {
    /// False where only the salt check protects the file from other processes.
    pub(super) fn excludes_others(&self) -> bool {
        self.record.is_some()
    }

    /// Whether others still find the file this lock is on. Someone may have removed it, and then the lock keeps nobody out.
    pub(super) fn still_there(&self) -> bool {
        self.record.as_ref().is_none_or(|file| is_at(file, &self.claim.0))
    }
}

enum Refused {
    Busy,
    Broken(String),
}

/// Takes the lock, retrying for `wait` while someone else has it. Never call it with the state lock held: readers would wait too.
pub(super) fn acquire(vault: &Path, wait: Duration) -> Result<ProcessLock, String> {
    let folder = vault.parent().ok_or("store path has no parent")?;
    let broken = |e: String| format!("The Password Store could not be reserved for writing ({e}), so nothing was changed.");
    std::fs::create_dir_all(folder).map_err(|e| broken(e.to_string()))?;
    let path = folder.canonicalize().map_err(|e| broken(e.to_string()))?.join(files::LOCK);
    let end = Instant::now() + wait;
    loop {
        match try_once(vault, &path) {
            Ok(lock) => return Ok(lock),
            Err(Refused::Busy) if Instant::now() < end => std::thread::sleep(RETRY),
            Err(Refused::Busy) => return Err(BUSY.into()),
            Err(Refused::Broken(e)) => return Err(broken(e)),
        }
    }
}

fn try_once(vault: &Path, path: &Path) -> Result<ProcessLock, Refused> {
    let claim = Claim::new(path.to_owned()).ok_or(Refused::Busy)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| Refused::Broken(e.to_string()))?;
    files::hooks::point(vault, "lock-opened");
    match record_lock(vault, &file) {
        // Replaced between the open and the lock: whoever comes now locks the new file, so take that one.
        Ok(()) if !is_at(&file, path) => Err(Refused::Busy),
        Ok(()) => Ok(ProcessLock { record: Some(file), claim }),
        Err(e) => match e.raw_os_error() {
            Some(libc::EAGAIN | libc::EACCES | libc::EINTR) => Err(Refused::Busy),
            // EINVAL is what fcntl(2) names for a file that cannot be locked.
            Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL) => Ok(ProcessLock { record: None, claim }),
            _ => Err(Refused::Broken(e.to_string())),
        },
    }
}

fn is_at(file: &std::fs::File, path: &Path) -> bool {
    let same = |a: &std::fs::Metadata, b: &std::fs::Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
    matches!((file.metadata(), std::fs::symlink_metadata(path)), (Ok(a), Ok(b)) if same(&a, &b))
}

fn record_lock(vault: &Path, file: &std::fs::File) -> Result<(), Error> {
    for (step, code) in [("lock-unsupported", libc::ENOTSUP), ("lock-broken", libc::EIO)] {
        if files::hooks::fails(vault, step) {
            return Err(Error::from_raw_os_error(code));
        }
    }
    // SAFETY: a zeroed `flock` is valid (the whole file), and the descriptor is open for the call.
    let taken = unsafe {
        let mut lock: libc::flock = std::mem::zeroed();
        lock.l_type = libc::F_WRLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) == 0
    };
    if taken { Ok(()) } else { Err(Error::last_os_error()) }
}
