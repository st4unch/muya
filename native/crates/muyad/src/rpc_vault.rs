//! `vault.change_password` (docs/prd-vault-change-password.md §2): the operator's change of the master password. It sends no
//! event and runs no unlock hook, because an open store stays open and nothing that uses a secret notices the new key.

use crate::rpc::{touchid_error, unlock_error};
use muya_core::credstore::{self, CredStore};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroize::Zeroizing;

/// How many changes run now, for `vault.status`: the app asks after an answer that never came.
#[derive(Default)]
pub struct Changing(AtomicUsize);

struct Running<'a>(&'a Changing);

impl Changing {
    pub fn now(&self) -> bool {
        self.0.load(Ordering::SeqCst) > 0
    }

    fn begin(&self) -> Running<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Running(self)
    }
}

// A drop runs on every way out, a panic too.
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Deserialize)]
struct Params {
    current: Zeroizing<String>,
    new: Zeroizing<String>,
}

pub fn change_password(vault: &CredStore, changing: &Changing, params: &str) -> Result<Value, String> {
    let _running = changing.begin();
    // A fixed text: the parser's own can quote a value, and here a value is a password.
    let p: Params = serde_json::from_str(params).map_err(|_| "The request was not understood.")?;
    let changed = credstore::change_password(&p.current, &p.new, vault).map_err(|e| unlock_error(&e))?;
    let touch_id = changed.touch_id.map(|kept| match kept {
        Ok(()) => json!({ "enabled": true }),
        Err(e) => json!({ "enabled": false, "error": touchid_error(e) }),
    });
    Ok(json!({ "changed": true, "unlocked": changed.unlocked, "touchId": touch_id, "notes": changed.notes }))
}
