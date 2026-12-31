//! Changing the master password (docs/prd-vault-change-password.md). Only the derivations run without a lock; the change is
//! made from the entries in memory, under the process lock and then the state lock, and the rename commits it.

use super::process_lock::{self, WAIT};
use super::{derive_key, files, keychain, marker, new_kdf, open, read_blob, save, CredStore, KdfParams, StoreData, KEY_LEN};
use std::path::Path;
use std::sync::{Once, PoisonError, RwLock, RwLockReadGuard};
use zeroize::Zeroizing;

pub const BLANK_NEW: &str = "Choose a new master password.";
pub const SAME_AS_CURRENT: &str = "The new password is the same as the current one.";
pub const DIFFERS: &str = "The store file and the open store differ, so the password was not changed. Copy anything you still need, then lock the store, unlock it, check your entries and try again.";
const REPLACED_MEANWHILE: &str = "The store file was replaced by another change in the meantime, so the password was not changed. Try again.";
const NO_RECORD_LOCKS: &str = "This disk has no file locks, so Muya could not make sure that no other copy of Muya was writing at the same time.";
const NO_MARKER: &str = "Muya could not note that the earlier password is no longer valid, so it cannot warn you yet if an older copy of Muya brings it back. It tries again by itself.";

pub struct Changed {
    pub unlocked: bool,
    /// Touch ID, when it was on: still on with the new key, or off with the reason.
    pub touch_id: Option<Result<(), String>>,
    pub notes: Vec<String>,
    /// Of the file this change wrote, as `FileFacts` has it.
    pub salt_digest: String,
}

/// What the derivations gave: nothing here needs a lock.
pub(super) struct Keys {
    salt: Vec<u8>,
    current: Zeroizing<[u8; KEY_LEN]>,
    new: Zeroizing<[u8; KEY_LEN]>,
    kdf: KdfParams,
}

/// Held shared by a running change until it is committed, and for good by an exit.
static RUNNING: RwLock<()> = RwLock::new(());

pub(super) type Running = RwLockReadGuard<'static, ()>;

pub(super) fn start() -> Running {
    RUNNING.read().unwrap_or_else(PoisonError::into_inner)
}

/// A planned exit waits here for a running change; one that has not started yet never does. More than one caller may come.
pub fn finish_changes_before_exit() {
    static EXIT: Once = Once::new();
    EXIT.call_once(|| std::mem::forget(RUNNING.write().unwrap_or_else(PoisonError::into_inner)));
}

/// The checks that cost no derivation. The new password meets the rule of creation and nothing more.
pub(super) fn check(current: &str, new: &str) -> Result<(), String> {
    if new.trim().is_empty() {
        return Err(BLANK_NEW.into());
    }
    if new == current {
        return Err(SAME_AS_CURRENT.into());
    }
    Ok(())
}

pub(super) fn derive(path: &Path, current: &[u8], new: &[u8]) -> Result<Keys, String> {
    let salt = read_blob(path)?.kdf.salt;
    let kdf = new_kdf();
    let keys = Keys { current: derive_key(current, &salt)?, new: derive_key(new, &kdf.salt)?, salt, kdf };
    files::hooks::point(path, "P1");
    Ok(keys)
}

/// Every error means that the file is byte for byte what it was; success that only the new password opens it.
pub(super) fn commit(path: &Path, store: &CredStore, keys: &Keys) -> Result<Changed, String> {
    let lock = process_lock::acquire(path, WAIT)?;
    let mut guard = store.0.lock().map_err(|_| "state poisoned")?;
    let blob = read_blob(path)?;
    if guard.as_ref().is_some_and(|u| u.kdf.salt != blob.kdf.salt) {
        return Err(DIFFERS.into());
    }
    if blob.kdf.salt != keys.salt {
        return Err(REPLACED_MEANWHILE.into());
    }
    let plaintext = Zeroizing::new(open(&keys.current, &blob.nonce, &blob.ciphertext)?);
    let in_file: StoreData = serde_json::from_slice(&plaintext).map_err(|_| "store decode: not a store")?;
    if guard.as_ref().is_some_and(|u| u.data != in_file) {
        return Err(DIFFERS.into());
    }
    let entries = guard.as_ref().map_or(&in_file, |u| &u.data);
    let save::Written { nonce, mut notes } = save::write(path, &lock, &keys.new, &keys.kdf, entries)?;
    if let Some(u) = guard.as_mut() {
        u.key = keys.new.clone();
        u.kdf = keys.kdf.clone();
        u.nonce = nonce;
    }
    if !lock.excludes_others() {
        notes.push(NO_RECORD_LOCKS.into());
    }
    if marker::record(path, &keys.salt).is_err() {
        notes.push(NO_MARKER.into());
    }
    Ok(Changed { unlocked: guard.is_some(), touch_id: None, notes, salt_digest: marker::digest(&keys.kdf.salt) })
}

/// The commit and what follows it outside the locks. After the commit nothing fails the call.
pub(super) fn finish(path: &Path, store: &CredStore, keys: &Keys, running: Running) -> Result<Changed, String> {
    let _following = keychain::Following::begin(path);
    let mut changed = commit(path, store, keys)?;
    drop(running);
    files::hooks::point(path, "before-keychain");
    changed.touch_id = keychain::follow_change(path, &keys.current, &keys.new, &mut changed.notes);
    Ok(changed)
}

pub(super) fn change_at(path: &Path, store: &CredStore, current: &str, new: &str) -> Result<Changed, String> {
    check(current, new)?;
    let running = start();
    let keys = derive(path, current.as_bytes(), new.as_bytes())?;
    finish(path, store, &keys, running)
}

/// Changes the master password of the store at its usual place, open or locked; it stays as it is. Blocks for two derivations.
pub fn change_password(current: &str, new: &str, store: &CredStore) -> Result<Changed, String> {
    change_at(&files::default_vault()?, store, current, new)
}
