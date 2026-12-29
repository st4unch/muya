//! Password Store entries that a session handed to its background agents and crew runs
//! (docs/prd-autonomous-model-providers.md §5, §7.6). In memory only, so no file names an entry that an agent may use.

use crate::credstore::{self, CredStore, LOCKED_MSG};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroizing;

pub const MAX_HANDED: usize = 16;
const MAX_COPIES: usize = 64;
const LASTS_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub label: String,
}

struct Hand {
    entries: Vec<Entry>,
    /// On the wall clock, so that sleep counts.
    until_ms: u64,
}

#[derive(Default)]
struct Inner {
    hands: HashMap<String, Hand>,
    /// By entry id, for the time the store is locked. Only while agents may add on their own.
    copies: HashMap<String, Zeroizing<String>>,
    keep: bool,
    /// Lets a test move the clock.
    #[cfg(any(test, feature = "test-hooks"))]
    skew_ms: u64,
}

impl Inner {
    fn now(&self) -> u64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        #[cfg(any(test, feature = "test-hooks"))]
        let now = now + self.skew_ms;
        now
    }

    fn prune(&mut self) {
        let now = self.now();
        self.hands.retain(|_, h| h.until_ms > now);
        let hands = &self.hands;
        self.copies.retain(|id, _| hands.values().any(|h| h.entries.iter().any(|e| &e.id == id)));
    }
}

/// Whose list counts for an agent: its own, or that of its crew run.
pub fn agent_key(id: &str) -> String {
    format!("agent:{id}")
}

pub fn run_key(id: &str) -> String {
    format!("run:{id}")
}

pub struct Handed {
    vault: Arc<CredStore>,
    inner: Mutex<Inner>,
}

impl Handed {
    pub fn new(vault: Arc<CredStore>) -> Self {
        Self { vault, inner: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The entries behind the labels, each once. Needs the open store.
    pub fn resolve(&self, labels: &[String]) -> Result<Vec<Entry>, String> {
        if labels.is_empty() {
            return Ok(vec![]);
        }
        let all = credstore::list_meta(&self.vault).map_err(|_| format!("VAULT_LOCKED: {LOCKED_MSG}"))?;
        let mut out: Vec<Entry> = vec![];
        for label in labels {
            let label = crate::secret_refs::unwrap_name(label.trim());
            // The text is not repeated: it could be a key sent by mistake.
            let found = all.iter().find(|m| m.label == label).ok_or("NOT_FOUND: `secrets` names an entry that is not in the Password Store (see list_secrets).")?;
            if !out.iter().any(|e| e.id == found.id) {
                out.push(Entry { id: found.id.clone(), label: found.label.clone() });
            }
        }
        if out.len() > MAX_HANDED {
            return Err(too_many());
        }
        Ok(out)
    }

    /// Adds entries to a list and starts its day again.
    pub fn give(&self, key: &str, entries: Vec<Entry>) -> Result<(), String> {
        let mut g = self.lock();
        g.prune();
        let mut all = g.hands.get(key).map(|h| h.entries.clone()).unwrap_or_default();
        for e in entries {
            if !all.iter().any(|had| had.id == e.id) {
                all.push(e);
            }
        }
        if all.len() > MAX_HANDED {
            return Err(too_many());
        }
        if g.keep {
            let new: Vec<&Entry> = all.iter().filter(|e| !g.copies.contains_key(&e.id)).collect();
            if g.copies.len() + new.len() > MAX_COPIES {
                return Err(format!("LIMIT: Agents hold {MAX_COPIES} entries already. Stop agents that are done."));
            }
            let taken: Vec<_> = new.into_iter().filter_map(|e| Some((e.id.clone(), credstore::secret_for_id(&self.vault, &e.id).ok().flatten()?))).collect();
            g.copies.extend(taken);
        }
        let until_ms = g.now() + LASTS_MS;
        g.hands.insert(key.into(), Hand { entries: all, until_ms });
        Ok(())
    }

    pub fn labels(&self, key: &str) -> Option<Vec<String>> {
        let mut g = self.lock();
        g.prune();
        g.hands.get(key).map(|h| h.entries.iter().map(|e| e.label.clone()).collect())
    }

    /// The entry of that name (or id: an SSH server can name it so) on the list, or why there is none.
    pub fn entry(&self, key: &str, label: &str) -> Result<Entry, String> {
        let mut g = self.lock();
        g.prune();
        let Some(hand) = g.hands.get(key) else {
            return Err("FORBIDDEN: The Password Store entries of this agent have ended (after a day, or because Muya started again). Whoever started you can hand them on again.".into());
        };
        // The text is not repeated: it could be a key.
        hand.entries.iter().find(|e| e.label == label || e.id == label).cloned().ok_or_else(|| "FORBIDDEN: That Password Store entry was not handed to this agent. list_secrets shows the ones it may use.".into())
    }

    /// The value for that list: from the open store, or from the copy while it is locked.
    pub fn value(&self, key: &str, label: &str) -> Result<Zeroizing<String>, String> {
        let entry = self.entry(key, label)?;
        match credstore::secret_for_id(&self.vault, &entry.id) {
            Ok(Some(value)) => Ok(value),
            Ok(None) => Err("NOT_FOUND: That Password Store entry no longer exists.".into()),
            Err(_) => self.lock().copies.get(&entry.id).cloned().ok_or_else(|| {
                super::waits::refuse(super::waits::Refused::Locked);
                format!("VAULT_LOCKED: {LOCKED_MSG}")
            }),
        }
    }

    /// The agent was stopped or removed, or the run is over.
    pub fn end(&self, key: &str) {
        let mut g = self.lock();
        g.hands.remove(key);
        g.prune();
    }

    /// The store was unlocked, or the mode changed: copies as the entries are now, or none.
    pub fn refresh(&self, keep: bool) {
        let mut g = self.lock();
        g.keep = keep;
        g.copies.clear();
        g.prune();
        if !keep {
            return;
        }
        let mut ids: Vec<String> = g.hands.values().flat_map(|h| h.entries.iter().map(|e| e.id.clone())).collect();
        ids.sort();
        ids.dedup();
        ids.truncate(MAX_COPIES);
        let taken: Vec<_> = ids.into_iter().filter_map(|id| credstore::secret_for_id(&self.vault, &id).ok().flatten().map(|v| (id, v))).collect();
        g.copies.extend(taken);
    }

    /// Lock, or the end of all access: no value stays in memory.
    pub fn forget_copies(&self) {
        self.lock().copies.clear();
    }

    /// What must not show in an answer to an agent, also while the store is locked.
    pub fn masks(&self) -> Vec<(String, Zeroizing<String>)> {
        let g = self.lock();
        let label = |id: &str| g.hands.values().flat_map(|h| &h.entries).find(|e| e.id == id).map(|e| e.label.clone()).unwrap_or_else(|| "entry".into());
        g.copies.iter().map(|(id, v)| (label(id), v.clone())).collect()
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn skip_ms(&self, ms: u64) {
        self.lock().skew_ms += ms;
    }
}

fn too_many() -> String {
    format!("LIMIT: An agent or crew run can be given {MAX_HANDED} Password Store entries at most.")
}
