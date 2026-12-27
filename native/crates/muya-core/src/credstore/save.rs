//! Every write of the vault file. The rename is the only commit point: before it an error means that the file is as it was,
//! after it nothing counts as a failure and what is left to say is a note.

use super::process_lock::{self, ProcessLock, BUSY, WAIT};
use super::{files, marker, open, open_blob, parse_blob, seal, CredStore, Credential, KdfParams, SealedBlob, StoreData, Unlocked, BLOB_VERSION, KEY_LEN, MAGIC};
use sha2::{Digest, Sha256};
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
    // Before the edit, so that it works on what the file has now. A refusal counts only when there is something to write.
    let current = refresh(path, u);
    let before = u.data.clone();
    let saved = edit(&mut u.data).and_then(|edit| match edit {
        Edit::Nothing(out) if !matches!(current, Ok(true)) => Ok(out),
        Edit::Nothing(out) | Edit::Write(out) => {
            current?;
            remember(&before, &mut u.data);
            u.data.takes_over = true;
            let written = write(path, &lock, &u.key, &u.kdf, &u.data)?;
            u.nonce = written.nonce;
            for note in written.notes {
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

/// Brings memory up to what another copy of Muya saved with the same password. The salt marks a password generation: a change
/// writes a fresh one, an ordinary save keeps it and changes the nonce. A missing file may be written again, because the entries
/// in memory are then the last copy. True when memory has again what an older Muya had lost from the file: it must be written.
fn refresh(path: &Path, u: &mut Unlocked) -> Result<bool, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(UNREADABLE.into()),
    };
    let blob = parse_blob(&bytes).map_err(|_| UNREADABLE)?;
    if blob.kdf.salt != u.kdf.salt {
        return Err(CHANGED_ELSEWHERE.into());
    }
    if blob.nonce == u.nonce {
        return Ok(false);
    }
    let had = std::mem::replace(u, open_blob(blob, u.key.clone()).map_err(|_| UNREADABLE)?).data;
    crate::debuglog::log("[vault] another copy of Muya had saved the store file; its entries were taken over");
    let read = u.data.clone();
    if !read.takes_over {
        put_back(&mut u.data, had.clone());
    }
    remember(&had, &mut u.data);
    leave_out_removed(&mut u.data, &had.removed);
    Ok(u.data != read)
}

/// How many earlier values of an entry are known: sign-ins get a new one every hour, and an older Muya may run for days.
const REPLACED_KEPT: usize = 200;
/// How many removed entries are known.
const REMOVED_KEPT: usize = 1000;

fn digest(parts: &[&str]) -> Zeroizing<String> {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    Zeroizing::new(hash.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect())
}

fn value_of(c: &Credential) -> Zeroizing<String> {
    digest(&[&c.secret, c.key_passphrase.as_ref().map_or("", |p| p)])
}

/// The keys of `StoreData::replaced`.
fn credential(id: &str) -> String {
    format!("credential:{id}")
}

fn sign_in(name: &str) -> String {
    format!("sign-in:{name}")
}

/// Notes the values of `before` that `now` has no longer. Of a credential that was removed only its id stays.
fn remember(before: &StoreData, now: &mut StoreData) {
    let mut gone = Vec::new();
    for b in &before.credentials {
        if now.credentials.iter().any(|n| n.id == b.id && (&n.secret, &n.key_passphrase) != (&b.secret, &b.key_passphrase)) {
            gone.push((credential(&b.id), value_of(b)));
        }
    }
    for (name, token) in &before.gateway_oauth {
        if now.gateway_oauth.get(name) != Some(token) {
            gone.push((sign_in(name), digest(&[token])));
        }
    }
    for (entry, value) in gone {
        let values = now.replaced.entry(entry).or_default();
        if !values.contains(&value) {
            values.push(value);
            let drop = values.len().saturating_sub(REPLACED_KEPT);
            values.drain(..drop);
        }
    }
    let there = |id: &str| now.credentials.iter().any(|c| c.id == id);
    for b in &before.credentials {
        if !there(&b.id) && !now.removed.contains(&b.id) {
            now.removed.push(b.id.clone());
        }
    }
    let drop = now.removed.len().saturating_sub(REMOVED_KEPT);
    now.removed.drain(..drop);
    now.replaced.retain(|entry, _| entry.strip_prefix("credential:").is_none_or(there));
    now.put_back.retain(|id| there(id));
}

/// An id is made once, so an entry whose id was removed is one that an older Muya still had, whichever Muya wrote the file last.
fn leave_out_removed(now: &mut StoreData, known: &[String]) {
    for id in known {
        if !now.removed.contains(id) {
            now.removed.push(id.clone());
        }
    }
    let before = now.credentials.len();
    now.credentials.retain(|c| !now.removed.contains(&c.id));
    let left_out = before - now.credentials.len();
    if left_out > 0 {
        now.put_back.retain(|id| !now.removed.contains(id));
        crate::debuglog::log(&format!("[vault] an older Muya had written {left_out} removed entries again; they were left out"));
    }
}

/// A Muya before 5.0.28 writes only what it knew when it was unlocked, so what is missing in its file was lost, not removed, and
/// a secret that was replaced before is set back, not chosen. Any other entry that both have stays as in the file.
fn put_back(file: &mut StoreData, had: StoreData) {
    let mut back = 0;
    let replaced = |entry: String, value| had.replaced.get(&entry).is_some_and(|values| values.contains(&value));
    file.put_back = had.put_back;
    for c in had.credentials {
        let id = c.id.clone();
        match file.credentials.iter_mut().find(|f| f.id == c.id) {
            None => file.credentials.push(c),
            Some(f) if value_of(f) != value_of(&c) && replaced(credential(&id), value_of(f)) => {
                (f.secret, f.secret_kind, f.key_passphrase) = (c.secret, c.secret_kind, c.key_passphrase);
            }
            Some(_) => continue,
        }
        back += 1;
        if !file.put_back.contains(&id) {
            file.put_back.push(id);
        }
    }
    // A sign-in that was removed is known by its value: the same name can be signed in again.
    file.gateway_oauth.retain(|name, f| had.gateway_oauth.contains_key(name) || !replaced(sign_in(name), digest(&[f])));
    for (name, token) in had.gateway_oauth {
        let lost = file.gateway_oauth.get(&name).is_none_or(|f| *f != token && replaced(sign_in(&name), digest(&[f])));
        if lost {
            file.gateway_oauth.insert(name, token);
            back += 1;
        }
    }
    file.replaced = had.replaced;
    for (id, secret) in had.model_providers {
        file.model_providers.entry(id).or_insert_with(|| { back += 1; secret });
    }
    for (field, value) in had.other {
        file.other.entry(field).or_insert_with(|| { back += 1; value });
    }
    if back > 0 {
        crate::debuglog::log(&format!("[vault] an older Muya had lost {back} entries from the store file or set them back; they were put back"));
    }
}

/// Removes the temporary file unless it took the vault's name.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) struct Written {
    pub(super) nonce: Vec<u8>,
    pub(super) notes: Vec<String>,
}

/// Seals `data` and puts it under the vault's name.
pub(super) fn write(path: &Path, lock: &ProcessLock, key: &[u8; KEY_LEN], kdf: &KdfParams, data: &StoreData) -> Result<Written, String> {
    let plaintext = Zeroizing::new(serde_json::to_vec(data).map_err(|e| e.to_string())?);
    let (nonce, ciphertext) = seal(key, &plaintext)?;
    let blob = SealedBlob { magic: MAGIC.to_string(), version: BLOB_VERSION, kdf: kdf.clone(), nonce: nonce.clone(), ciphertext };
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
    if !lock.still_there() {
        // The temporary name may be another writer's by now, so it is left alone; the next write overwrites it.
        std::mem::forget(temporary);
        return Err(BUSY.into());
    }
    if files::hooks::fails(path, "rename") {
        return Err("test hook: the file is not renamed".into());
    }
    std::fs::rename(&temporary.0, path).map_err(|e| format!("the store file could not be replaced: {e}"))?;
    std::mem::forget(temporary);
    files::hooks::point(path, "P3");
    let folder = path.parent().ok_or("store path has no parent").map(std::fs::File::open);
    let synced = !files::hooks::fails(path, "folder-sync") && matches!(folder, Ok(Ok(folder)) if full_sync(&folder).is_ok());
    Ok(Written { nonce, notes: if synced { vec![] } else { vec![FOLDER_NOT_SYNCED.into()] } })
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
