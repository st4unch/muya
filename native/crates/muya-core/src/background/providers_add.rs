//! Model providers that agents add on their own (docs/prd-autonomous-model-providers.md §7): who may, what is refused
//! before anything is contacted, and storing exactly what was checked. A child of `providers`, for its lock and file.

use super::agent::{read, record, Wish};
use super::*;
use crate::background::handed::Handed;
use crate::gateway::audit::record_model_provider_attempt;
use std::time::Duration;

/// Providers in the list that agents added.
pub const MAX_ADDED: usize = 16;
const MAX_MODELS_AT_ONCE: usize = 4;
/// How long the check of a form counts for the save that follows.
const CHECK_COUNTS: Duration = Duration::from_secs(5 * 60);
const MAX_CHECKED: usize = 8;
const UNUSABLE: &str = "BAD_FIELD: This entry cannot be used as a model key.";
const NOTHING_STORED: &str = "Nothing was stored.";

/// Who calls `model_provider_propose`.
#[derive(Debug, Clone, Default)]
pub struct Adder {
    /// Whose agents may use what is added; empty = the operator started this agent.
    pub owner: String,
    /// The name shown: the tab's, or the agent's.
    pub label: String,
    /// For the audit: a session id, or `background:<id>`.
    pub caller: String,
    /// The list of handed entries that counts; None = an agent in a tab, which may name any.
    pub list: Option<String>,
}

/// What passed every rule that needs no connection.
pub(in crate::background) struct Plan {
    pub provider: Provider,
    pub entry: String,
    pub with_models: bool,
    /// A provider this caller added before that lost its key.
    again: Option<String>,
    secret: ModelSecret,
    who: Adder,
    locks: u64,
}

impl Plan {
    /// Scheme, host and port, as the audit and the notification show them.
    pub fn origin(&self) -> String {
        origin(&self.provider.base_url).map_or_else(String::new, |(scheme, host, port)| format!("{scheme}://{host}:{port}"))
    }

    pub fn caller(&self) -> &Adder {
        &self.who
    }

    /// Whether a text from the server holds the key, plain or encoded.
    pub fn leaks(&self, text: &str) -> bool {
        let Some(key) = &self.secret.key else { return false };
        crate::secret_refs::redact(text, &[("key".into(), key.clone())]) != text
    }
}

pub(in crate::background) enum Planned {
    Proposed(Proposed),
    Ready { id: String, models: Vec<String> },
    Check(Box<Plan>),
}

/// What the app's check of a form found, for the save that follows.
pub(super) struct Checked {
    at: Instant,
    destination: Destination,
    models: Vec<Model>,
    compat: Map<String, Value>,
    outcome: Value,
}

impl Checked {
    pub fn outcome_for(self, p: &Provider) -> Option<Value> {
        let same = self.destination == destination(p) && self.models == p.models && self.compat == p.compat;
        (same && self.at.elapsed() < CHECK_COUNTS).then_some(self.outcome)
    }
}

impl Provider {
    /// Until the operator shares it, a provider that an agent added serves the session that added it, and the operator.
    pub(super) fn may_use(&self, owner: &str) -> bool {
        self.shared || owner.is_empty() || self.added_by.as_ref().is_none_or(|by| by.owner == owner)
    }
}

fn names(p: &Provider) -> Vec<String> {
    p.models.iter().map(|m| format!("{}/{}", p.id, m.id)).collect()
}

impl Providers {
    pub fn handed(&self) -> &Handed {
        &self.handed
    }

    /// Whether agents may add providers on their own. While the store is locked, as it was at the last unlock.
    fn adds(&self, g: &mut Inner) -> bool {
        match self.vault_state() {
            Vault::Unlocked => g.adds = credstore::agents_add(&self.cfg.vault).unwrap_or(false),
            Vault::Locked => {}
            Vault::Missing => g.adds = false,
        }
        g.adds
    }

    pub(super) fn agents_add_now(&self, g: &mut Inner) -> bool {
        self.adds(g)
    }

    /// `background.config.agentsAdd`: the operator's standing decision.
    pub fn set_agents_add(&self, on: bool) -> Result<(), String> {
        match self.vault_state() {
            Vault::Unlocked => {}
            Vault::Locked => return Err(vault_locked()),
            Vault::Missing => return Err(fail("VAULT_MISSING", "Set up the Password Store first.")),
        }
        let mut g = self.lock();
        credstore::set_agents_add(&self.cfg.vault, on).map_err(|e| format!("The setting could not be saved ({e})."))?;
        g.adds = on;
        self.handed.refresh(on);
        self.audit("agentsAdd", if on { "on" } else { "off" }, &[], "", false);
        drop(g);
        self.done();
        Ok(())
    }

    /// `background.config.share`: every agent may use it from now on.
    pub fn share(&self, id: &str) -> Result<(), String> {
        let mut g = self.lock();
        self.find(&g, id)?;
        let mut next = g.saved.clone();
        next.providers.iter_mut().filter(|p| p.id == id).for_each(|p| p.shared = true);
        self.commit(&mut g, next)?;
        self.audit("share", id, &["shared"], "", false);
        drop(g);
        self.done();
        Ok(())
    }

    /// The page showed what agents added.
    pub fn seen(&self) {
        let mut g = self.lock();
        if g.saved.providers.iter().any(|p| p.added_by.as_ref().is_some_and(|by| by.at > g.saved.agents_add_seen_at)) {
            let next = Saved { agents_add_seen_at: now_ms(), ..g.saved.clone() };
            let _ = self.commit(&mut g, next);
        }
    }

    /// Steps 2 to 9 of §7.1. Nothing is contacted; a name may be looked up.
    pub(in crate::background) fn plan(&self, args: &Value, who: &Adder) -> Result<Planned, String> {
        let Wish { draft, secret } = read(args)?;
        let entry = match (&who.list, &secret) {
            (Some(list), Some(label)) => Some(self.handed.entry(list, label)?),
            (None, Some(label)) => Some(self.entry_named(label)?),
            (Some(_), None) => return Err(fail("BAD_FIELD", "Name the Password Store entry you were given in `secret`.")),
            (None, None) => None,
        };
        let adds = self.adds(&mut self.lock());
        let Some(entry) = entry.clone().filter(|_| adds) else {
            return self.propose_draft(draft, entry.map(|e| e.id), who).map(Planned::Proposed);
        };
        if draft.header_names.as_ref().is_some_and(|h| !h.is_empty()) {
            return Err(fail("BAD_FIELD", "A server that needs extra headers can only be proposed: send it without `secret`, and the operator enters the values."));
        }
        if draft.auth.as_deref() == Some("none") {
            return Err(fail("BAD_FIELD", "`auth` none sends no key, so `secret` has no use. Send it without `secret`."));
        }
        let with_models = draft.models.as_ref().is_some_and(|m| !m.is_empty());
        let mut new = record(draft, &who.owner, &who.label, false)?;
        new.approval = Approval::Approved;
        new.proposed_by = None;
        new.added_by = Some(AddedBy { owner: who.owner.clone(), session: shown_name(&who.label), at: new.created_at });
        let locks;
        let mut again = None;
        {
            let mut g = self.lock();
            if let Some(why) = g.read_only {
                return Err(fail("NEWER_FILE", why));
            }
            self.prune(&mut g);
            locks = g.locks;
            let wanted = new.name.to_lowercase();
            if let Some(old) = g.saved.providers.iter().find(|p| p.name.to_lowercase() == wanted) {
                let ids = |p: &Provider| p.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
                let mine = old.added_by.as_ref().is_some_and(|by| by.owner == who.owner) && destination(old) == destination(&new) && ids(old) == ids(&new);
                match self.state(&g, old) {
                    "ready" if mine => return Ok(Planned::Ready { id: old.id.clone(), models: names(old) }),
                    "needs_key" if mine => again = Some(old.id.clone()),
                    _ => return Err(fail("NAME_TAKEN", "A provider with this name already exists (names ignore case). Choose another name.")),
                }
            }
            self.room(&g, again.is_some())?;
        }
        if new.models.len() > MAX_MODELS_AT_ONCE {
            return Err(fail("LIMIT", format_args!("At most {MAX_MODELS_AT_ONCE} models can be added in one call.")));
        }
        let key = self.value_for(who, &entry.id, &entry.label)?;
        // One sentence for every reason: it must tell nothing about the value.
        if key.is_empty() || key.len() > MAX_KEY || !header_allowed("x-key", &key) || key.contains("sk-ant-oat") {
            return Err(UNUSABLE.into());
        }
        self.check_address(&new).map_err(|e| e.replace("\"baseUrl\"", "\"url\"").replace("\"plainHttp\" is needed to send over http:// inside your network.", "\"url\" must use https:// for a server that is not on this Mac."))?;
        let secret = ModelSecret { key: Some(key), destination: destination(&new), keep_while_locked: true, ..Default::default() };
        Ok(Planned::Check(Box::new(Plan { provider: new, entry: entry.label, with_models, again, secret, who: who.clone(), locks })))
    }

    /// Exactly that name in the open store.
    fn entry_named(&self, label: &str) -> Result<crate::background::handed::Entry, String> {
        match self.vault_state() {
            Vault::Missing => return Err(fail("VAULT_MISSING", "There is no Password Store yet. The operator sets it up in Muya.")),
            Vault::Locked => return Err(vault_locked()),
            Vault::Unlocked => {}
        }
        self.handed.resolve(&[label.to_string()]).ok().and_then(|mut e| e.pop()).ok_or_else(|| {
            if agent::looks_like_key(label) { agent::NEVER.to_string() } else { fail("NOT_FOUND", "No Password Store entry has that name (see list_secrets).") }
        })
    }

    fn value_for(&self, who: &Adder, id: &str, label: &str) -> Result<Zeroizing<String>, String> {
        match &who.list {
            Some(list) => self.handed.value(list, label),
            None => credstore::secret_for_id(&self.cfg.vault, id).map_err(|_| vault_locked())?.ok_or_else(|| fail("NOT_FOUND", "That Password Store entry no longer exists.")),
        }
    }

    fn room(&self, g: &Inner, again: bool) -> Result<(), String> {
        if again {
            return Ok(());
        }
        if g.saved.providers.iter().filter(|p| p.added_by.is_some()).count() >= MAX_ADDED {
            return Err(fail("LIMIT", format_args!("Agents have added {MAX_ADDED} providers. The operator can remove some in Agents › Configuration.")));
        }
        if g.saved.providers.len() >= MAX_PROVIDERS {
            return Err(fail("LIMIT", format_args!("There can be at most {MAX_PROVIDERS} providers.")));
        }
        Ok(())
    }

    /// Whether what `plan` allowed still holds. Under the lock.
    fn still(&self, g: &mut Inner, plan: &Plan) -> Result<(), String> {
        let changed = || fail("CHANGED", format_args!("Something changed during the check. {NOTHING_STORED}"));
        if g.locks != plan.locks {
            return Err(fail("VAULT_LOCKED", format_args!("The operator locked the Password Store. {NOTHING_STORED}")));
        }
        let entitled = match &plan.who.list {
            Some(list) => self.handed.value(list, &plan.entry).is_ok(),
            None => self.vault_state() == Vault::Unlocked,
        };
        if !entitled || !self.adds(g) {
            return Err(changed());
        }
        let wanted = plan.provider.name.to_lowercase();
        let taken = g.saved.providers.iter().any(|p| p.name.to_lowercase() == wanted && plan.again.as_deref() != Some(&p.id));
        let lost = plan.again.as_ref().is_some_and(|id| !g.saved.providers.iter().any(|p| &p.id == id && destination(p) == plan.secret.destination));
        if taken || lost {
            return Err(changed());
        }
        self.room(g, plan.again.is_some())
    }

    /// The grant of a check, noted before anything is contacted. `provider` is the plan's, with the models to ask.
    pub(in crate::background) fn trial_of(&self, plan: &Plan) -> Result<Grant, String> {
        let shell = (self.cfg.shell)();
        let mut g = self.lock();
        self.still(&mut g, plan)?;
        record_model_provider_attempt(&self.cfg.audit_dir, "attempt", &plan.provider.name, &plan.who.caller, &plan.entry, &plan.origin());
        let mut target = target_of(&plan.provider, plan.secret.destination.clone(), Some(plan.secret.clone()), shell);
        target.provider = format!("muya-test-{:012x}", rand::rng().random::<u64>() & 0xffff_ffff_ffff);
        self.cfg.proxy.grant(target, "provider-test")
    }

    pub(in crate::background) fn note_failed(&self, plan: &Plan) {
        record_model_provider_attempt(&self.cfg.audit_dir, "attempt_failed", &plan.provider.name, &plan.who.caller, &plan.entry, &plan.origin());
    }

    /// Stores what was checked, with the secret that was checked: the entry is not read again.
    pub(in crate::background) fn add_checked(&self, plan: Plan, compat: Map<String, Value>, outcome: Value) -> Result<(String, Vec<String>), String> {
        let mut g = self.lock();
        self.prune(&mut g);
        self.still(&mut g, &plan)?;
        let mut new = plan.provider;
        match &plan.again {
            Some(id) => {
                let old = self.find(&g, id)?;
                (new.id, new.created_at, new.shared) = (old.id.clone(), old.created_at, old.shared);
                new.changed_at = new.changed_at.max(old.changed_at + 1);
            }
            None => {
                while g.saved.providers.iter().any(|p| p.id == new.id) {
                    new.id = new_provider_id(&new.name);
                }
            }
        }
        new.compat = compat;
        new.last_test = Some(outcome);
        check_record(&new, true)?;
        // The vault first, as in `apply`. While it is locked by idle time the key waits for the next unlock.
        let open = self.vault_state() == Vault::Unlocked;
        let previous = if open {
            credstore::model_secret_set(&self.cfg.vault, &new.id, Some(plan.secret.clone())).map_err(|e| format!("The key could not be saved ({e}). {NOTHING_STORED}"))?
        } else {
            None
        };
        new.key_stored = open;
        let mut next = g.saved.clone();
        match next.providers.iter_mut().find(|p| p.id == new.id) {
            Some(slot) => *slot = new.clone(),
            None => next.providers.push(new.clone()),
        }
        if let Err(e) = self.commit(&mut g, next) {
            if open {
                let edit = credstore::ModelSecretEdit { previous, now: Some(plan.secret) };
                if let Err(undo) = credstore::model_secret_undo(&self.cfg.vault, &new.id, edit) {
                    crate::debuglog::log(&format!("[background] a vault entry without a provider was left: {undo}"));
                }
            }
            return Err(e);
        }
        if open {
            g.waiting.remove(&new.id);
            self.hold(&mut g, &new.id);
        } else {
            g.waiting.insert(new.id.clone(), plan.secret);
        }
        record_model_provider_attempt(&self.cfg.audit_dir, "add", &new.id, &plan.who.caller, &plan.entry, &origin(&new.base_url).map_or_else(String::new, |(s, h, p)| format!("{s}://{h}:{p}")));
        drop(g);
        self.done();
        let models = names(&new);
        Ok((new.id, models))
    }

    /// Keys that were added while the store was locked, now that it is open. One that cannot be written keeps waiting.
    pub(super) fn write_waiting(&self, g: &mut Inner) {
        for id in g.waiting.keys().cloned().collect::<Vec<_>>() {
            let Some(secret) = g.waiting.get(&id).cloned() else { continue };
            let fits = g.saved.providers.iter().any(|p| p.id == id && p.enabled && destination(p) == secret.destination);
            let has = self.entry(&id).is_some();
            if !fits || has || credstore::model_secret_set(&self.cfg.vault, &id, Some(secret)).is_ok() {
                g.waiting.remove(&id);
            }
        }
    }

    /// Keeps the outcome of an app's check for the save that follows.
    pub(in crate::background) fn keep_checked(&self, id: &str, p: &Provider, compat: &Map<String, Value>, outcome: Value) {
        let mut g = self.lock();
        g.checked.retain(|_, c| c.at.elapsed() < CHECK_COUNTS);
        if g.checked.len() >= MAX_CHECKED {
            g.checked.clear();
        }
        g.checked.insert(id.into(), Checked { at: Instant::now(), destination: destination(p), models: p.models.clone(), compat: compat.clone(), outcome });
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn waiting_keys(&self) -> usize {
        self.lock().waiting.len()
    }
}

fn shown_name(label: &str) -> String {
    crate::background::shown(label, MAX_NAME)
}
