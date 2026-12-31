//! The derived key for the Touch ID unlock: when it is written, followed and dropped. Where it lives is `enclave`. A test
//! build has a stand-in, whose failures and pauses a test can switch. (The name is from when the key was in the Keychain.)

use super::{biometric_available_at, files, set_biometric_pref_at, KEY_LEN};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

#[cfg(any(test, feature = "test-hooks"))]
use stand_in as backend;
#[cfg(not(any(test, feature = "test-hooks")))]
use system as backend;

pub(super) use backend::{load_key, store_key, visible};

/// Deleting a key that is not there is done, not failed. macOS says "could not be found" for it.
pub(super) fn delete_key(vault: &Path) -> Result<(), String> {
    backend::delete_key(vault).or_else(|e| {
        if e.contains("not found") || e.contains("could not be found") {
            Ok(())
        } else {
            Err(format!("The Touch ID key could not be deleted: {e}"))
        }
    })
}

/// The preference first: with it off, a key that could not be deleted is never asked for. Gives back what went wrong.
pub(super) fn turn_off(vault: &Path) -> Vec<String> {
    let pref = set_biometric_pref_at(&files::beside(vault, files::PREFS), false);
    let key = delete_key(vault);
    pref.err().map(|e| format!("The Touch ID setting could not be saved: {e}")).into_iter().chain(key.err()).collect()
}

/// Per vault: changes of the master password between their commit and the end of `follow_change`, and how many have ended.
static CHANGES: Mutex<Option<HashMap<PathBuf, (usize, u64)>>> = Mutex::new(None);

fn count<T>(vault: &Path, f: impl FnOnce(&mut (usize, u64)) -> T) -> T {
    let mut all = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
    f(all.get_or_insert_default().entry(vault.to_owned()).or_default())
}

/// Held from before the commit until the new key is sealed or Touch ID is off.
pub(super) struct Following(PathBuf);

impl Following {
    pub(super) fn begin(vault: &Path) -> Self {
        count(vault, |c| c.0 += 1);
        Self(vault.to_owned())
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        count(&self.0, |c| *c = (c.0 - 1, c.1 + 1));
    }
}

/// To be asked before the cached key is read, for `turn_off_unless_changing`.
pub(super) fn changes(vault: &Path) -> u64 {
    count(vault, |c| c.1)
}

/// `None`: a change runs or has ended since `seen`, so the key that was read then is no reason to turn Touch ID off.
pub(super) fn turn_off_unless_changing(vault: &Path, seen: u64) -> Option<Vec<String>> {
    count(vault, |c| (*c == (0, seen)).then(|| turn_off(vault)))
}

/// After a change of the master password: the new key replaces the cached one, or Touch ID is off. `None` when it was not on.
pub(super) fn follow_change(vault: &Path, old: &[u8; KEY_LEN], key: &[u8; KEY_LEN], notes: &mut Vec<String>) -> Option<Result<(), String>> {
    let prefs = files::beside(vault, files::PREFS);
    if !biometric_available_at(&prefs) {
        return None;
    }
    let stored = store_key(vault, None, old, key).and_then(|()| {
        // Turned off while the key was being written: the operator's choice wins.
        if biometric_available_at(&prefs) { Ok(()) } else { Err("it was turned off meanwhile".into()) }
    });
    if stored.is_err() {
        notes.extend(turn_off(vault));
    }
    Some(stored)
}

/// The sealed file next to the vault (`enclave`).
#[cfg(not(any(test, feature = "test-hooks")))]
mod system {
    use super::super::enclave::{self, EnclaveKey, Proof};
    use super::{Path, KEY_LEN};

    pub fn store_key(vault: &Path, new: Option<EnclaveKey>, known: &[u8; KEY_LEN], key: &[u8; KEY_LEN]) -> Result<(), String> {
        enclave::store(vault, new, known, key)
    }

    pub fn load_key(vault: &Path, proof: Option<&Proof>) -> Result<[u8; KEY_LEN], String> {
        enclave::load(vault, proof.ok_or("Touch ID did not answer.")?)
    }

    pub fn delete_key(vault: &Path) -> Result<(), String> {
        enclave::delete(vault)
    }

    pub fn visible(vault: &Path) -> Result<bool, String> {
        Ok(enclave::exists(vault))
    }
}

/// `keychain/` in the hooks folder next to the vault. Without it every write is refused, as macOS does for an unsigned build.
#[cfg(any(test, feature = "test-hooks"))]
mod stand_in {
    use super::super::enclave::{EnclaveKey, Proof};
    use super::{files::hooks, Path, KEY_LEN};
    use std::io::Write;
    use std::path::PathBuf;

    const MISSING: &str = "The specified item could not be found in the keychain.";
    const REFUSED: &str = "Keychain write failed: A required entitlement isn't present.";

    fn folder(vault: &Path, call: &str) -> Option<PathBuf> {
        let dir = hooks::dir(vault).join("keychain");
        let mut calls = std::fs::OpenOptions::new().append(true).create(true).open(dir.join("calls")).ok()?;
        writeln!(calls, "{call}").unwrap();
        Some(dir)
    }

    pub fn store_key(vault: &Path, _: Option<EnclaveKey>, _: &[u8; KEY_LEN], key: &[u8; KEY_LEN]) -> Result<(), String> {
        let dir = folder(vault, "store").filter(|_| !hooks::fails(vault, "keychain-store")).ok_or(REFUSED)?;
        std::fs::write(dir.join("item"), key).map_err(|e| e.to_string())
    }

    pub fn load_key(vault: &Path, _: Option<&Proof>) -> Result<[u8; KEY_LEN], String> {
        let dir = folder(vault, "load").ok_or(MISSING)?;
        std::fs::read(dir.join("item")).map_err(|_| MISSING)?.try_into().map_err(|_| "wrong length".to_string())
    }

    pub fn delete_key(vault: &Path) -> Result<(), String> {
        let dir = folder(vault, "delete").ok_or(MISSING)?;
        if hooks::fails(vault, "keychain-delete") {
            return Err("test hook: the key is not deleted".into());
        }
        std::fs::remove_file(dir.join("item")).map_err(|_| MISSING.to_string())
    }

    pub fn visible(vault: &Path) -> Result<bool, String> {
        Ok(folder(vault, "visible").is_some_and(|dir| dir.join("item").exists()))
    }
}
