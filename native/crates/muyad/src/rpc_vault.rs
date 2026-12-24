//! `vault.change_password` (docs/prd-vault-change-password.md §2): the operator's change of the master password. It sends no
//! event and runs no unlock hook, because an open store stays open and nothing that uses a secret notices the new key.

use crate::rpc::{touchid_error, unlock_error};
use muya_core::credstore::{self, CredStore};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use zeroize::Zeroizing;

/// For `vault.status`, which the app asks when an answer never came: how many changes run now, and the answer of the last one
/// that worked with the salt digest it left, so that a change by another copy of Muya is not taken for it.
#[derive(Default)]
pub struct Changing {
    running: AtomicUsize,
    last: Mutex<Value>,
}

struct Running<'a>(&'a Changing);

impl Changing {
    pub fn now(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
    }

    pub fn last(&self) -> Value {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn begin(&self) -> Running<'_> {
        self.running.fetch_add(1, Ordering::SeqCst);
        Running(self)
    }
}

// A drop runs on every way out, a panic too.
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Deserialize)]
struct Params {
    current: Zeroizing<String>,
    new: Zeroizing<String>,
}

/// Parameters of a vault call. A fixed text: the parser's own can quote a value, and here a value is a password or a secret.
pub fn parse<T: serde::de::DeserializeOwned>(params: &str) -> Result<T, String> {
    serde_json::from_str(params).map_err(|_| "The request was not understood.".into())
}

pub fn change_password(vault: &CredStore, changing: &Changing, params: &str) -> Result<Value, String> {
    let _running = changing.begin();
    let p: Params = parse(params)?;
    let changed = credstore::change_password(&p.current, &p.new, vault).map_err(|e| unlock_error(&e))?;
    let touch_id = changed.touch_id.map(|kept| match kept {
        Ok(()) => json!({ "enabled": true }),
        Err(e) => json!({ "enabled": false, "error": touchid_error(e) }),
    });
    let answer = json!({ "changed": true, "unlocked": changed.unlocked, "touchId": touch_id, "notes": changed.notes });
    let mut last = answer.clone();
    last["saltDigest"] = changed.salt_digest.into();
    *changing.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
    Ok(answer)
}
