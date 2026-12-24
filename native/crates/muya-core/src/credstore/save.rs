//! Every write of the vault file. The rename is the only commit point: before it an error means that the file is as it was,
//! after it nothing counts as a failure and what is left to say is a note.

use super::process_lock::{self, ProcessLock, WAIT};
use super::{files, marker, open, parse_blob, seal, CredStore, KdfParams, SealedBlob, StoreData, BLOB_VERSION, KEY_LEN, MAGIC};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub(super) const CHANGED_ELSEWHERE: &str = "The Password Store file was changed by another copy of Muya on this Mac. Your last edit was not saved. Copy anything you still need, then lock the store and unlock it again.";
const UNREADABLE: &str = "The Password Store file cannot be read or is not a Muya vault. It was left as it is and your last edit was not saved. Copy anything you still need.";
const FOLDER_NOT_SYNCED: &str = "The store file was written, but macOS did not confirm that its folder is on the disk. After a power loss in the next moments the earlier file could be back.";

pub(super) enum Edit<T> {
    Write(T),
    /// There was nothing to change.
    Nothing(T),
}

/// One edit of the open store: into memory, then into the file. When the file is not written, memory is as before the edit.
/// Calls no hook and sends no event, because a caller may hold a lock of its own.
pub(super) fn edit_store<T>(
    store: &CredStore,
    path: &Path,
    locked: &str,
    edit: impl FnOnce(&mut StoreData) -> Result<Edit<T>, String>,
) -> Result<T, String> {
    if store.0.lock().map_err(|_| "state poisoned")?.is_none() {
        return Err(locked.into());
    }
    // The process lock first: whoever waits for it does not keep readers out.
    let lock = process_lock::acquire(path, WAIT)?;
    let mut guard = store.0.lock().map_err(|_| "state poisoned")?;
    let u = guard.as_mut().ok_or(locked)?;
    let _ = marker::write_pending(path);
    let before = u.data.clone();
    let saved = edit(&mut u.data).and_then(|edit| match edit {
        Edit::Nothing(out) => Ok(out),
        Edit::Write(out) => {
            same_generation(path, &u.kdf.salt)?;
            for note in write(path, &lock, &u.key, &u.kdf, &u.data)? {
                crate::debuglog::log(&format!("[vault] {note}"));
            }
            Ok(out)
        }
    });
    if saved.is_err() {
        u.data = before;
    }
    saved
}

/// The salt marks a password generation: a change writes a fresh one, an ordinary save keeps it. A missing file may be written
/// again, because the entries in memory are then the last copy.
fn same_generation(path: &Path, salt: &[u8]) -> Result<(), String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(UNREADABLE.into()),
    };
    match parse_blob(&bytes) {
        Ok(blob) if blob.kdf.salt == salt => Ok(()),
        Ok(_) => Err(CHANGED_ELSEWHERE.into()),
        Err(_) => Err(UNREADABLE.into()),
    }
}

/// Removes the temporary file unless it took the vault's name.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Seals `data` and puts it under the vault's name. The answer holds the notes.
pub(super) fn write(path: &Path, lock: &ProcessLock, key: &[u8; KEY_LEN], kdf: &KdfParams, data: &StoreData) -> Result<Vec<String>, String> {
    let plaintext = Zeroizing::new(serde_json::to_vec(data).map_err(|e| e.to_string())?);
    let (nonce, ciphertext) = seal(key, &plaintext)?;
    let blob = SealedBlob { magic: MAGIC.to_string(), version: BLOB_VERSION, kdf: kdf.clone(), nonce, ciphertext };
    let bytes = serde_json::to_vec(&blob).map_err(|e| e.to_string())?;

    let mut name = files::TEMPORARY.to_string();
    if !lock.excludes_others() {
        name.push_str(&format!("-{:016x}", rand::random::<u64>()));
    }
    let temporary = Temporary(files::beside(path, &name));
    write_new(path, &temporary.0, &bytes).map_err(|e| format!("the store file could not be written: {e}"))?;
    if files::hooks::fails(path, "read-back") {
        std::fs::write(&temporary.0, bytes.iter().rev().copied().collect::<Vec<_>>()).map_err(|e| e.to_string())?;
    }
    read_back(&temporary.0, key, data)?;
    files::hooks::point(path, "P2");
    if files::hooks::fails(path, "rename") {
        return Err("test hook: the file is not renamed".into());
    }
    std::fs::rename(&temporary.0, path).map_err(|e| format!("the store file could not be replaced: {e}"))?;
    std::mem::forget(temporary);
    files::hooks::point(path, "P3");
    let folder = path.parent().ok_or("store path has no parent").map(std::fs::File::open);
    let synced = !files::hooks::fails(path, "folder-sync") && matches!(folder, Ok(Ok(folder)) if full_sync(&folder).is_ok());
    Ok(if synced { vec![] } else { vec![FOLDER_NOT_SYNCED.into()] })
}

/// A new file, never one that is already there and never through a link.
fn write_new(vault: &Path, temporary: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    match std::fs::remove_file(temporary) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(temporary)?;
    if files::hooks::fails(vault, "write") {
        file.write_all(&bytes[..bytes.len() / 2])?;
        return Err(Error::from_raw_os_error(libc::ENOSPC));
    }
    file.write_all(bytes)?;
    if files::hooks::fails(vault, "sync") {
        return Err(Error::from_raw_os_error(libc::EIO));
    }
    full_sync(&file)
}

/// `fsync` leaves the data in the drive's cache on macOS; the full flush does not. Not every file system offers it.
fn full_sync(file: &std::fs::File) -> std::io::Result<()> {
    // SAFETY: the descriptor is open for the call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } != -1 {
        return Ok(());
    }
    match std::io::Error::last_os_error() {
        e if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOTTY)) => {
            // SAFETY: as above.
            if unsafe { libc::fsync(file.as_raw_fd()) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        }
        e => Err(e),
    }
}

/// Opens the new file as an unlock would, while the old one still exists.
fn read_back(temporary: &Path, key: &[u8; KEY_LEN], data: &StoreData) -> Result<(), String> {
    let same = || -> Result<bool, String> {
        let blob = parse_blob(&std::fs::read(temporary).map_err(|e| e.to_string())?)?;
        let plaintext = Zeroizing::new(open(key, &blob.nonce, &blob.ciphertext)?);
        Ok(serde_json::from_slice::<StoreData>(&plaintext).map_err(|e| e.to_string())? == *data)
    };
    match same() {
        Ok(true) => Ok(()),
        _ => Err("the new store file did not read back as it was written, so it was not used".into()),
    }
}
