//! The derived key in the macOS Keychain, for the Touch ID unlock. A test build has only the stand-in: the calls into the
//! system are not compiled into it, because a throwaway `HOME` does not separate the Keychain.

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
            Err(format!("Keychain delete failed: {e}"))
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

/// Held from before the commit until the Keychain has the new key or Touch ID is off.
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
pub(super) fn follow_change(vault: &Path, key: &[u8; KEY_LEN], notes: &mut Vec<String>) -> Option<Result<(), String>> {
    let prefs = files::beside(vault, files::PREFS);
    if !biometric_available_at(&prefs) {
        return None;
    }
    let stored = store_key(vault, key).and_then(|()| {
        // Turned off while the key was being written: the operator's choice wins.
        if biometric_available_at(&prefs) { Ok(()) } else { Err("it was turned off meanwhile".into()) }
    });
    if stored.is_err() {
        notes.extend(turn_off(vault));
    }
    Some(stored)
}

#[cfg(not(any(test, feature = "test-hooks")))]
mod system {
    use super::{Path, KEY_LEN};
    use security_framework::passwords::{
        delete_generic_password_options, generic_password, set_generic_password_options, AccessControlOptions, PasswordOptions,
    };

    #[cfg(not(feature = "e2e"))]
    const SERVICE: &str = "com.staunch.muya.vault";
    #[cfg(feature = "e2e")]
    const SERVICE: &str = "com.staunch.muya.e2e.vault";
    const ACCOUNT: &str = "master-key";

    /// Bit flags proven against the `security-framework` 3.7.0 source
    /// (`passwords_options.rs`): `OR` means EITHER constraint satisfies the gate.
    fn biometric_or_passcode_flags() -> AccessControlOptions {
        AccessControlOptions::BIOMETRY_CURRENT_SET | AccessControlOptions::DEVICE_PASSCODE | AccessControlOptions::OR
    }

    // D17: an e2e build runs with HOME redirected, and these calls go through the default keychain lookup (this item
    // lives in the data-protection keychain, which has no path to name), so the e2e vault never touches a keychain.
    fn e2e_no_keychain() -> Result<(), String> {
        if cfg!(feature = "e2e") {
            return Err("Touch ID unlock is not available in this test build".into());
        }
        Ok(())
    }

    /// Write `key` to the Keychain under the biometry-or-passcode gate. Deletes any
    /// existing item first — access-control attributes are safest set on a fresh
    /// insert rather than relying on `SecItemUpdate`'s partial-attribute semantics
    /// (see PRD §2 "Re-key uyumu").
    pub fn store_key(_: &Path, key: &[u8; KEY_LEN]) -> Result<(), String> {
        e2e_no_keychain()?;
        let _ = delete_generic_password_options(PasswordOptions::new_generic_password(SERVICE, ACCOUNT));
        let mut opts = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
        opts.use_protected_keychain();
        opts.set_access_control_options(biometric_or_passcode_flags());
        set_generic_password_options(key, opts).map_err(|e| format!("Keychain write failed: {e}"))
    }

    /// Read the cached key back. This is the call that triggers the OS Touch
    /// ID/passcode prompt (nothing on our side drives biometry directly).
    pub fn load_key(_: &Path) -> Result<[u8; KEY_LEN], String> {
        e2e_no_keychain()?;
        let mut opts = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
        opts.use_protected_keychain();
        let bytes = generic_password(opts).map_err(|e| e.message().unwrap_or_else(|| "Touch ID unlock is not available".to_string()))?;
        bytes.try_into().map_err(|_| "Keychain-cached key has the wrong length — re-enable Touch ID unlock".to_string())
    }

    pub fn delete_key(_: &Path) -> Result<(), String> {
        e2e_no_keychain()?;
        delete_generic_password_options(PasswordOptions::new_generic_password(SERVICE, ACCOUNT)).map_err(|e| e.message().unwrap_or_else(|| e.to_string()))
    }

    /// Whether THIS app can see the vault's Keychain item. Looks at attributes only and never asks for the secret or for
    /// authentication, so it cannot raise the Touch ID prompt and decrypts nothing. Classic Muya's item is written into
    /// classic's own keychain access group, so Native normally cannot see it until the user unlocks once with the master
    /// password and Native writes its own (unlock itself is not wired in this build: S6).
    pub fn visible(_: &Path) -> Result<bool, String> {
        e2e_no_keychain()?;
        use security_framework::item::{ItemClass, ItemSearchOptions};
        let mut q = ItemSearchOptions::new();
        q.class(ItemClass::generic_password())
            .service(SERVICE)
            .account(ACCOUNT)
            .load_attributes(true)
            .skip_authenticated_items(true)
            .ignore_legacy_keychains();
        match q.search() {
            Ok(found) => Ok(!found.is_empty()),
            Err(e) if e.code() == -25300 => Ok(false), // errSecItemNotFound
            // errSecInteractionNotAllowed / errSecAuthFailed: the item exists but is gated.
            Err(e) if e.code() == -25308 || e.code() == -25293 => Ok(true),
            Err(e) => Err(format!("Keychain probe failed: {e}")),
        }
    }
}

/// `keychain/` in the hooks folder next to the vault. Without it every write is refused, as macOS does for an unsigned build.
#[cfg(any(test, feature = "test-hooks"))]
mod stand_in {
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

    pub fn store_key(vault: &Path, key: &[u8; KEY_LEN]) -> Result<(), String> {
        let dir = folder(vault, "store").filter(|_| !hooks::fails(vault, "keychain-store")).ok_or(REFUSED)?;
        std::fs::write(dir.join("item"), key).map_err(|e| e.to_string())
    }

    pub fn load_key(vault: &Path) -> Result<[u8; KEY_LEN], String> {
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
