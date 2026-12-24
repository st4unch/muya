//! Which salts of the vault were replaced by a change of the master password. A Muya without the guarded save can write its old
//! copy back; the salt of the file then says so. Written only after a change is done, so a crash can never cause wrong advice.

use super::{files, process_lock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const KEPT: usize = 5;

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    salt: String,
    at: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Marker {
    superseded: Vec<Entry>,
}

/// Entries whose write failed, with their marker file: tried again at the next save or status.
static PENDING: Mutex<Vec<(PathBuf, Entry)>> = Mutex::new(Vec::new());

fn pending() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Entry)>> {
    PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A short name for a password generation. The salt is public; the digest only keeps it readable.
pub(super) fn digest(salt: &[u8]) -> String {
    Sha256::digest(salt).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn load(file: &Path) -> Marker {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// `load` for a writer, who would otherwise replace what it could not read. A damaged marker is set aside, so it is told once.
fn load_to_write(file: &Path) -> Result<Marker, String> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Marker::default()),
        Err(e) => return Err(e.to_string()),
    };
    serde_json::from_slice(&bytes).or_else(|e| {
        std::fs::rename(file, files::beside(file, files::DAMAGED_MARKER)).map_err(|e| e.to_string())?;
        crate::debuglog::log(&format!("[vault] the list of earlier master passwords was damaged ({e}); it was kept as {}", files::DAMAGED_MARKER));
        Ok(Marker::default())
    })
}

fn write(vault: &Path, file: &Path, entries: &[Entry]) -> Result<(), String> {
    if files::hooks::fails(vault, "marker") {
        return Err("test hook: the marker is not written".into());
    }
    let mut marker = load_to_write(file)?;
    marker.superseded.retain(|old| entries.iter().all(|new| new.salt != old.salt));
    marker.superseded.extend_from_slice(entries);
    let drop = marker.superseded.len().saturating_sub(KEPT);
    marker.superseded.drain(..drop);
    crate::fsutil::atomic_write(file, &serde_json::to_vec(&marker).map_err(|e| e.to_string())?)
}

/// Call with the process lock held, after the commit.
pub(super) fn record(vault: &Path, salt: &[u8]) -> Result<(), String> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let file = files::beside(vault, files::MARKER);
    pending().push((file, Entry { salt: digest(salt), at }));
    write_pending(vault)
}

/// Writes what an earlier attempt could not. Call with the process lock held.
pub(super) fn write_pending(vault: &Path) -> Result<(), String> {
    let file = files::beside(vault, files::MARKER);
    let mut all = pending();
    let mine: Vec<Entry> = all.iter().filter(|(f, _)| *f == file).map(|(_, e)| e.clone()).collect();
    if mine.is_empty() {
        return Ok(());
    }
    write(vault, &file, &mine)?;
    all.retain(|(f, _)| *f != file);
    Ok(())
}

/// The same for a caller without the lock; it does not wait for one.
pub(super) fn retry(vault: &Path) {
    let file = files::beside(vault, files::MARKER);
    if pending().iter().any(|(f, _)| *f == file) {
        if let Ok(_lock) = process_lock::acquire(vault, std::time::Duration::ZERO) {
            let _ = write_pending(vault);
        }
    }
}

pub(super) fn is_superseded(vault: &Path, salt: &[u8]) -> bool {
    let (file, salt) = (files::beside(vault, files::MARKER), digest(salt));
    load(&file).superseded.iter().any(|e| e.salt == salt) || pending().iter().any(|(f, e)| *f == file && e.salt == salt)
}
