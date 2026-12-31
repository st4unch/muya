//! The gateway's side of the operator's standing approvals (docs/prd-agent-reach.md 5.5, 5.6): the judgement after an
//! agent's add or update, the operator's list of rules, and the entry binding of an approved server.
//! Lock order: the gateway state, then the store.

use super::{agent::By, config::BoundEntry, config::Record, config::Store, rules, Failure, Gateway, Result, Secret, VaultAccess};
use crate::credstore::{self, CredStore};
use crate::gateway::audit;
use serde_json::{json, Value};
use std::sync::Arc;
use zeroize::Zeroizing;

const CHANGED: &str = "The Password Store entry of this server changed. Approve the server again.";

pub(super) const CHANGED_SINCE: &str = "The server or its Password Store entry changed after it was shown. Review it again.";

const UNKNOWN: &str = "Muya does not know this approval. Approve the server again.";

fn store_error(message: String) -> Failure {
    Failure::new(if message == credstore::LOCKED_MSG { "vault_locked" } else { "server_unavailable" }, message)
}

impl Gateway {
    /// Once, directly after an agent added or changed `name`: approves it when a rule covers it. Whatever is
    /// unsure leaves it pending, without a word about rules.
    pub(super) async fn judge(self: &Arc<Self>, name: &str, session: &str) -> bool {
        let Some(store) = self.store() else { return false };
        // A rule that another copy of Muya removed counts as removed.
        credstore::refresh(&store);
        let found = self.state.lock().unwrap().config.servers.iter().find(|r| r.definition.name == name && r.pending()).cloned();
        let Some(record) = found else { return false };
        // Looked up before the rules are read, so that the time it takes says nothing about them. An address literal needs no look-up.
        let Some((host, port)) = rules::target(&record.definition) else { return false };
        let found = super::agent::resolve(host.trim_matches(['[', ']']), port).await;
        let covered = credstore::with_mcp_rules(&store, |all, id_of| rules::matching(&record.definition, id_of, all).is_some());
        if covered != Ok(true) {
            return false;
        }
        let Ok(Some(rule)) = self.approve_by(name, Some(&self.shown_hash(&record)), &|_, _| found.clone(), By::Agent) else { return false };
        audit::record_rule(&self.audit_dir(), "rule_approve_server", name, session, &rule);
        (self.emit)("muya://gateway-rule-approved", json!({"server": name, "host": host}));
        // Its tools; a failure here does not undo the approval, as with a click.
        let _ = self.discover(name, store.as_ref()).await;
        true
    }

    /// "Approve and always allow": saves the rule that covers this server, then approves it with the hash that was
    /// shown.
    pub fn allow(&self, name: &str, consent_hash: Option<&str>, addresses: &dyn Fn(&str, u16) -> Vec<std::net::IpAddr>) -> Result<()> {
        let locked = || Failure::new("vault_locked", "Unlock the Password Store to add a rule.");
        let store = self.store().filter(|s| credstore::is_unlocked(s)).ok_or_else(locked)?;
        let found = self.state.lock().unwrap().config.servers.iter().find(|r| r.definition.name == name && r.pending()).cloned();
        let record = found.ok_or_else(|| Failure::new("not_pending", "This server is not waiting for approval."))?;
        if consent_hash != Some(self.shown_hash(&record).as_str()) {
            return Err(Failure::new("consent_required", CHANGED_SINCE));
        }
        self.still_there(&record, consent_hash, addresses)?;
        let (host, port) = rules::target(&record.definition).ok_or_else(|| Failure::bad("No rule can cover this server: only an https address with Password Store entries or none."))?;
        let ids = credstore::with_mcp_rules(&store, |_, id_of| record.definition.refs().into_iter().map(|name| (name, id_of(name))).collect::<Vec<_>>()).map_err(store_error)?;
        if record.definition.has_credentials() && consent_hash != Some(asked_digest(&record, &|name| ids.iter().find(|(n, _)| *n == name)?.1.clone()).as_str()) {
            return Err(Failure::new("consent_required", CHANGED_SINCE));
        }
        let entries: Option<Vec<String>> = ids.into_iter().map(|(_, id)| id).collect();
        let entries = entries.ok_or_else(|| Failure::bad("The server names an entry that the Password Store does not have."))?;
        let rule = credstore::add_mcp_rule(&store, host, port, entries).map_err(store_error)?;
        audit::record_rule(&self.audit_dir(), "rule_add", name, "", &rule.id);
        self.approve_by(name, consent_hash, addresses, By::Allow)
            .map_err(|e| Failure::new(e.kind, format!("The rule is saved, the server still waits: {}", e.message)))?;
        self.audit_agent("operator_approve_server", name, "", "ok", record.definition.auth_method());
        Ok(())
    }

    /// For the app: the rules, with the entries by their present names and the servers each one approved.
    pub fn rules(&self) -> Result<Value> {
        let store = self.store().ok_or_else(|| store_error(credstore::LOCKED_MSG.into()))?;
        credstore::refresh(&store);
        let labels = credstore::list_meta(&store).map_err(store_error)?;
        let all = credstore::with_mcp_rules(&store, |all, _| all.to_vec()).map_err(store_error)?;
        let state = self.state.lock().unwrap();
        let listed: Vec<Value> = all
            .iter()
            .map(|rule| {
                let entries: Vec<Value> = rule.entries.iter().map(|id| json!({"id": id, "label": labels.iter().find(|m| &m.id == id).map(|m| &m.label)})).collect();
                let servers: Vec<&str> = state.config.servers.iter().filter(|r| by_rule(r, &rule.id)).map(|r| r.definition.name.as_str()).collect();
                json!({"id": rule.id, "host": rule.host, "port": rule.port, "entries": entries, "createdAt": rule.created_at, "servers": servers})
            })
            .collect();
        Ok(json!({"rules": listed}))
    }

    /// Removes a rule; with `switch_off` the servers it approved are disabled too. Answers the rules that are left.
    pub fn rule_remove(&self, id: &str, switch_off: bool) -> Result<Value> {
        let store = self.store().ok_or_else(|| store_error(credstore::LOCKED_MSG.into()))?;
        // Removed before the servers are looked at: an approval that runs now has saved, or finds no rule.
        credstore::remove_mcp_rule(&store, id).map_err(store_error)?;
        audit::record_rule(&self.audit_dir(), "rule_remove", "", "", id);
        if switch_off {
            let mut state = self.state.lock().unwrap();
            let mut next = state.config.clone();
            let mut off = vec![];
            for record in next.servers.iter_mut().filter(|r| by_rule(r, id)) {
                let was = record.clone();
                record.enabled = false;
                record.held_off = true;
                self.reseal(&was, record)?;
                off.push(record.definition.name.clone());
            }
            self.persist(&mut state, next)?;
            for name in off {
                Self::stop(&mut state, &name);
            }
        }
        self.rules()
    }

    /// A name of an approved server leads elsewhere: it waits for the operator again.
    fn entry_changed(&self, name: &str, hash: &str, reason: &str) {
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let found = next.servers.iter_mut().find(|r| r.definition.name == name && r.consent.definition_hash == hash && !r.pending());
        let Some(record) = found else { return };
        let Some(by) = record.added_by.as_mut() else { return };
        by.withdraw();
        by.reason = Some(reason.into());
        record.enabled = false;
        record.search_inside = false;
        record.tools.clear();
        // Unsaved, the check still refuses the next fetch.
        if self.persist(&mut state, next).is_err() {
            return;
        }
        // It is pending now, so only the store still knows it.
        if let Some(store) = self.store() {
            let _ = credstore::edit_mcp_approved(&store, |_, seals, _| Ok(seals.as_mut().and_then(|all| all.remove(name)).is_some()));
        }
        Self::stop(&mut state, name);
        drop(state);
        (self.emit)("muya://gateway-agent-updated", json!({"server": name, "session": "", "fields": ["credential"], "approvalNeeded": true}));
    }

    /// The store as this server may ask it: each name only while it leads to the entry it did at the approval.
    pub(super) fn bound<'a, A: VaultAccess + ?Sized>(&'a self, record: &'a Record, inner: &'a A) -> Bound<'a, A> {
        Bound { gateway: self, record, inner }
    }

    /// Saves in the store what is approved here: which definition, and which entries its names lead to now. With
    /// `by_rule` only when a rule covers it, whose id is the answer.
    pub(super) fn seal(&self, store: &CredStore, next: &mut Store, index: usize, by_rule: bool, shown: Option<&str>) -> Result<Option<String>> {
        let (mut uncovered, mut moved) = (false, false);
        let saved = credstore::edit_mcp_approved(store, |all, seals, id_of| {
            let rule = match by_rule {
                true => Some(rules::matching(&next.servers[index].definition, id_of, all).map(|r| r.id.clone()).ok_or_else(|| {
                    uncovered = true;
                    String::new()
                })?),
                false => None,
            };
            let record = &mut next.servers[index];
            if shown.is_some_and(|hash| record.definition.has_credentials() && hash != asked_digest(record, id_of)) {
                moved = true;
                return Err(String::new());
            }
            bind(record, id_of);
            seals.get_or_insert_default().insert(record.definition.name.clone(), digest(record));
            Ok(rule)
        });
        saved.map_err(|e| if moved { Failure::new("consent_required", CHANGED_SINCE) } else if uncovered { Failure::new("no_rule", "No rule covers this server.") } else { store_error(e) })
    }

    /// The operator's own save approves too.
    pub(super) fn seal_saved(&self, state: &mut super::State, name: &str) -> Result<()> {
        let Some(store) = self.store().filter(|s| credstore::is_unlocked(s)) else { return Ok(()) };
        let mut next = state.config.clone();
        let Some(index) = next.servers.iter().position(|r| r.definition.name == name && !r.pending() && r.definition.has_credentials()) else { return Ok(()) };
        if credstore::mcp_approved(&store, name, &digest(&next.servers[index])) == Ok(Some(true)) {
            return Ok(());
        }
        self.seal(&store, &mut next, index, false, None)?;
        self.persist(state, next)
    }

    /// At every unlock, before an agent can use the store. Approvals of an older Muya are taken over at the first one: a record
    /// that appears in the gateway's file later is unknown.
    pub(super) fn settle_approvals(&self) {
        let Some(store) = self.store() else { return };
        let mut state = self.state.lock().unwrap();
        if credstore::mcp_approved(&store, "", "") == Ok(None) {
            let mut next = state.config.clone();
            let taken = credstore::edit_mcp_approved(&store, |_, seals, id_of| Ok(take_over(&mut next, seals, id_of)));
            if taken.is_ok() {
                let _ = self.persist(&mut state, next);
            }
        }
        // Switched off while the store was locked.
        let off: Vec<_> = state.config.servers.iter().filter(|r| r.held_off).cloned().collect();
        for record in off {
            let _ = self.reseal(&Record { held_off: false, ..record.clone() }, &record);
        }
    }

    /// The approval of this server ends: writing it back into the gateway's file does not revive it. Needs the store when
    /// there is such an approval, since a locked one would still know it.
    pub(super) fn unseal(&self, name: &str, now: &Store) -> Result<()> {
        let approved = now.servers.iter().any(|r| r.definition.name == name && !r.pending() && r.definition.has_credentials());
        let Some(store) = self.store() else { return Ok(()) };
        if !credstore::is_unlocked(&store) {
            return match approved {
                true => Err(Failure::new("vault_locked", "Unlock the Password Store to change or remove this server: its approval is kept there. You can switch it off now.")),
                false => Ok(()),
            };
        }
        // An empty error: there was none, so nothing is written.
        let done = credstore::edit_mcp_approved(&store, |_, seals, _| {
            let all = seals.as_mut().ok_or_else(String::new)?;
            all.remove(name).map(drop).ok_or_else(String::new)
        });
        match done {
            Err(e) if !e.is_empty() => Err(store_error(e)),
            _ => Ok(()),
        }
    }

    /// What the operator is asked to approve: the definition and, while the store can say it, the entries its names lead to.
    /// Names can be moved between entries, so a name alone does not say which value would be sent.
    pub(super) fn shown_hash(&self, record: &Record) -> String {
        self.shown(record).0
    }

    /// That hash and the names before of the entries that an agent renamed, both of the same moment.
    pub(super) fn shown(&self, record: &Record) -> (String, credstore::Named) {
        let store = self.store().filter(|_| record.definition.has_credentials());
        match store.and_then(|store| credstore::entries_named(&store, &record.definition.refs()).ok()) {
            Some(named) => (asked_digest(record, &|name| named.get(name)?.0.clone()), named),
            None => (record.consent.definition_hash.clone(), Default::default()),
        }
    }

    /// The operator changed something beside the definition: a known approval stays known, an unknown one stays unknown.
    pub(super) fn reseal(&self, was: &Record, now: &Record) -> Result<()> {
        let (Some(store), true) = (self.store(), was.definition.has_credentials()) else { return Ok(()) };
        credstore::edit_mcp_approved(&store, |_, seals, _| {
            if let Some(seal) = seals.as_mut().and_then(|all| all.get_mut(&was.definition.name)).filter(|d| **d == digest(was)) {
                *seal = digest(now);
            }
            Ok(())
        }).map_err(store_error)
    }

    /// The entries that this server's names may lead to (none: an own server of the operator, which may name any). Refused
    /// when the store does not know this approval: the file of the gateway was changed by somebody else than Muya.
    fn sealed(&self, store: &CredStore, record: &Record) -> Result<Vec<BoundEntry>> {
        let (name, hash) = (&record.definition.name, &record.consent.definition_hash);
        let state = self.state.lock().unwrap();
        let found = state.config.servers.iter().find(|r| &r.definition.name == name && &r.consent.definition_hash == hash && !r.pending());
        let now = found.ok_or_else(|| Failure::unavailable("The server changed. Try again."))?;
        let known = credstore::mcp_approved(store, name, &digest(now)).map_err(store_error)?;
        if known.is_none() {
            return Err(Failure::unavailable("Muya could not save its approvals in the Password Store. Lock and unlock it once."));
        }
        if now.held_off {
            return Err(Failure::new("tool_disabled", "The operator switched this server off."));
        }
        if known == Some(true) {
            return Ok(now.added_by.as_ref().map(|by| by.bound_entries.clone()).unwrap_or_default());
        }
        let own = now.added_by.is_none();
        drop(state);
        if own {
            return Err(Failure::new("pending_approval", "Muya does not know this approval. Open the server on the MCP page and save it again."));
        }
        self.entry_changed(name, hash, UNKNOWN);
        Err(Failure::new("pending_approval", UNKNOWN))
    }
}

fn asked_digest(record: &Record, id_of: &dyn Fn(&str) -> Option<String>) -> String {
    let entries: Vec<_> = record.definition.refs().into_iter().map(|label| (label, id_of(label))).collect();
    super::config::digest(json!(["asked", record.definition.name, record.consent.definition_hash, entries]).to_string().as_bytes())
}

/// Notes which entries the names of a server lead to. The operator's own servers follow the name.
fn bind(record: &mut Record, id_of: &dyn Fn(&str) -> Option<String>) {
    let bound = record.definition.refs().into_iter().map(|label| BoundEntry { label: label.into(), id: id_of(label).unwrap_or_default() }).collect();
    if let Some(by) = record.added_by.as_mut() {
        by.bound_entries = bound;
    }
}

/// Once, for approvals of a Muya that did not save them in the store.
fn take_over(next: &mut Store, seals: &mut credstore::Approvals, id_of: &dyn Fn(&str) -> Option<String>) {
    if seals.is_some() {
        return;
    }
    let all = seals.insert(Default::default());
    // A name without an entry was never sent anything, so there is no approval in use to take over.
    let used = |r: &Record| r.definition.has_credentials() && r.definition.refs().into_iter().all(|name| id_of(name).is_some());
    // Whether an agent or the operator switched one off was not noted: it stays off until the operator turns it on.
    next.servers.iter_mut().filter(|r| !r.pending() && !r.enabled).for_each(|r| r.held_off = true);
    for record in next.servers.iter_mut().filter(|r| !r.pending() && used(r)) {
        if record.added_by.as_ref().is_some_and(|by| by.bound_entries.is_empty()) {
            bind(record, id_of);
        }
        all.insert(record.definition.name.clone(), digest(record));
    }
}

/// What an approval was given for.
fn digest(record: &Record) -> String {
    use sha2::{Digest, Sha256};
    let bound = record.added_by.as_ref().map(|by| &by.bound_entries);
    let text = json!([record.definition.name, record.consent.definition_hash, bound, record.held_off]).to_string();
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn by_rule(record: &Record, id: &str) -> bool {
    record.added_by.as_ref().is_some_and(|by| by.rule.as_deref() == Some(id))
}

pub(super) struct Bound<'a, A: ?Sized> {
    gateway: &'a Gateway,
    record: &'a Record,
    inner: &'a A,
}

impl<A: VaultAccess + ?Sized> VaultAccess for Bound<'_, A> {
    fn unlocked(&self) -> bool {
        self.inner.unlocked()
    }

    fn secret(&self, reference: &str) -> Result<Zeroizing<String>> {
        if !self.inner.unlocked() {
            return self.inner.secret(reference);
        }
        let Some(store) = self.gateway.store() else {
            return match &self.record.added_by {
                Some(by) if !by.bound_entries.is_empty() => Err(Failure::unavailable("The Password Store is not available.")),
                _ => self.inner.secret(reference),
            };
        };
        let entries = self.gateway.sealed(&store, self.record)?;
        if entries.is_empty() {
            return self.inner.secret(reference);
        }
        // Id and value in one step: what is checked is what is sent.
        let found = credstore::entry_for_ref(&store, reference).map_err(store_error)?;
        let id = found.as_ref().map_or("", |(id, _)| id);
        if !entries.iter().any(|b| b.label == reference && b.id == id) {
            self.gateway.entry_changed(&self.record.definition.name, &self.record.consent.definition_hash, CHANGED);
            return Err(Failure::new("pending_approval", CHANGED));
        }
        match found {
            Some((_, value)) => Ok(value),
            None => self.inner.secret(reference),
        }
    }

    fn redactions(&self) -> Vec<Secret> {
        self.inner.redactions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct Fx {
        temp: tempfile::TempDir,
        store: Arc<CredStore>,
        gateway: Arc<Gateway>,
        events: Arc<Mutex<Vec<(String, Value)>>>,
        port: u16,
        seen: Arc<AtomicUsize>,
    }

    /// A port that only counts who connects: an `https` server there is reached (or not) without speaking TLS.
    fn counter() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                count.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        (port, seen)
    }

    fn fx() -> Fx {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(credstore::test_store(temp.path()));
        for (name, value) in [("token", "SENTINEL-rule-1"), ("other", "SENTINEL-rule-2")] {
            credstore::add_credential(&store, name.into(), String::new(), "token".into(), value.into()).unwrap();
        }
        let events: Arc<Mutex<Vec<(String, Value)>>> = Default::default();
        let log = events.clone();
        let gateway = Gateway::open_with_events(temp.path(), temp.path(), Arc::new(move |e: &str, p: Value| log.lock().unwrap().push((e.into(), p)))).unwrap();
        gateway.attach_vault(&store);
        gateway.vault_unlocked();
        let (port, seen) = counter();
        Fx { temp, store, gateway, events, port, seen }
    }

    impl Fx {
        fn args(&self, name: &str, port: u16, secret: &str) -> Value {
            json!({"name": name, "url": format!("https://127.0.0.1:{port}/mcp"), "secret": secret, "sendAs": "bearer"})
        }

        fn definition(&self, args: Value) -> super::super::Definition {
            super::super::agent_definition(&args, &|_| Ok(true)).unwrap()
        }

        /// An agent's add, as the broker does it.
        async fn add(&self, name: &str, port: u16, secret: &str) -> Value {
            self.gateway.agent_add_server(self.definition(self.args(name, port, secret)), "sess-a").await.unwrap()
        }

        fn row(&self, name: &str) -> Value {
            self.gateway.list()["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == name).unwrap().clone()
        }

        fn hash(&self, name: &str) -> String {
            self.row(name)["consent"]["definitionHash"].as_str().unwrap().into()
        }

        fn allow(&self, name: &str) -> Result<()> {
            self.gateway.allow(name, Some(&self.hash(name)), &super::super::system_addresses)
        }

        fn rules(&self) -> Vec<Value> {
            self.gateway.rules().unwrap()["rules"].as_array().unwrap().clone()
        }

        fn audit(&self) -> Vec<Value> {
            let dir = self.temp.path().join(".claude/muya-audit");
            std::fs::read_dir(dir).unwrap().flatten().flat_map(|e| std::fs::read_to_string(e.path()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Value>>()).collect()
        }

        fn events(&self, name: &str) -> Vec<Value> {
            self.events.lock().unwrap().iter().filter(|e| e.0 == name).map(|e| e.1.clone()).collect()
        }

        fn sent(&self) -> usize {
            // The counting thread takes a moment.
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.seen.load(Ordering::SeqCst)
        }

        /// A rule for this port and `token`, made the way the card makes it.
        async fn ruled(&self) -> Value {
            self.add("first", self.port, "token").await;
            self.allow("first").unwrap();
            self.rules()[0].clone()
        }

        async fn run(&self, name: &str) -> Failure {
            self.gateway.run_audited(&format!("{name}.search"), &json!({}), self.store.as_ref(), false, "sess-a").await.result.unwrap_err()
        }
    }

    #[tokio::test]
    async fn the_card_saves_the_rule_and_approves_with_the_hash_that_was_shown() {
        let f = fx();
        f.add("first", f.port, "token").await;
        assert_eq!(f.row("first")["canAllow"], true);
        assert_eq!(f.gateway.allow("first", Some("0000"), &super::super::system_addresses).unwrap_err().kind, "consent_required");
        assert!(f.rules().is_empty(), "a hash that was not shown saves no rule");
        f.allow("first").unwrap();
        let rule = f.rules()[0].clone();
        assert_eq!((rule["host"].clone(), rule["port"].clone()), (json!("127.0.0.1"), json!(f.port)), "{rule}");
        assert_eq!(rule["entries"][0]["label"], "token", "{rule}");
        assert!(rule["entries"][0]["id"].is_string() && rule["createdAt"].is_string(), "{rule}");
        assert_eq!(rule["servers"], json!(["first"]));
        assert_eq!(f.row("first")["rule"], json!({"id": rule["id"], "host": "127.0.0.1"}));
        assert!(f.audit().iter().any(|l| l["tool"] == "rule_add" && l["rule"] == rule["id"]));
        assert!(f.events("muya://gateway-rule-approved").is_empty(), "a click is not told as a rule's work");
    }

    #[tokio::test]
    async fn a_matching_server_is_approved_at_once_and_the_answer_names_no_rule() {
        let f = fx();
        let rule = f.ruled().await;
        let before = f.sent();
        let answer = f.add("second", f.port, "token").await;
        assert_eq!((answer["pendingApproval"].clone(), answer["enabled"].clone()), (json!(false), json!(true)), "{answer}");
        let id = rule["id"].as_str().unwrap();
        for said in [answer, f.gateway.agent_list()] {
            let text = said.to_string().to_ascii_lowercase();
            assert!(!text.contains("rule") && !text.contains("canallow") && !text.contains("bound") && !text.contains(id), "{said}");
        }
        assert!(f.sent() > before, "its tools are looked for at once");
        assert_eq!(f.row("second")["rule"]["id"], rule["id"]);
        assert_eq!(f.rules()[0]["servers"], json!(["first", "second"]));
        assert_eq!(f.events("muya://gateway-rule-approved"), vec![json!({"server": "second", "host": "127.0.0.1"})]);
        assert_eq!(f.events("muya://gateway-agent-added").last().unwrap()["approvalNeeded"], false);
        let lines: Vec<Value> = f.audit().into_iter().filter(|l| l["tool"] == "rule_approve_server").collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!((lines[0]["server"].clone(), lines[0]["session"].clone(), lines[0]["rule"].clone()), (json!("second"), json!("sess-a"), rule["id"].clone()));
        assert!(!f.audit().iter().any(|l| l.to_string().contains("SENTINEL") || l.to_string().contains("\"token\"")));
    }

    #[tokio::test]
    async fn what_does_not_match_waits_and_nothing_is_sent_to_it() {
        let f = fx();
        f.ruled().await;
        let (other_port, other_seen) = counter();
        assert_eq!(f.add("port", other_port, "token").await["pendingApproval"], true);
        assert_eq!(f.add("entry", f.port, "other").await["pendingApproval"], true);
        for (name, args) in [
            ("plain", json!({"name": "plain", "url": format!("http://127.0.0.1:{}/mcp", f.port), "secret": "token", "sendAs": "bearer"})),
            ("local", json!({"name": "local", "program": "/bin/cat", "env": {"A": "token"}})),
        ] {
            let answer = f.gateway.agent_add_server(f.definition(args), "sess-a").await.unwrap();
            assert_eq!(answer["pendingApproval"], true, "{name}: {answer}");
        }
        assert_eq!(f.row("local")["canAllow"], false);
        assert_eq!(f.allow("local").unwrap_err().kind, "invalid_arguments");
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(other_seen.load(Ordering::SeqCst), 0);
        // Refused while the definition is read or stored, with no record.
        let userinfo = super::super::agent_definition(&json!({"name": "u", "url": format!("https://a@127.0.0.1:{}/mcp", f.port)}), &|_| Ok(true));
        assert!(userinfo.is_err());
        credstore::lock_store(&f.store).unwrap();
        let locked = f.gateway.agent_add_server(f.definition(f.args("late", f.port, "token")), "sess-a").await.unwrap_err();
        assert_eq!(locked.kind, "vault_locked");
        assert!(!f.gateway.list().to_string().contains("\"late\""));
    }

    #[tokio::test]
    async fn a_rule_removed_or_a_store_locked_before_the_judgement_leaves_it_pending() {
        let f = fx();
        let rule = f.ruled().await;
        f.gateway.agent_put(f.definition(f.args("locked", f.port, "token")), "sess-a").unwrap();
        credstore::lock_store(&f.store).unwrap();
        assert!(!f.gateway.judge("locked", "sess-a").await);
        assert_eq!(f.row("locked")["pending"], true);
        assert_eq!(f.gateway.rules().unwrap_err().kind, "vault_locked");

        let f2 = fx();
        let _ = rule;
        let rule = f2.ruled().await;
        f2.gateway.agent_put(f2.definition(f2.args("gone", f2.port, "token")), "sess-a").unwrap();
        f2.gateway.rule_remove(rule["id"].as_str().unwrap(), false).unwrap();
        assert!(!f2.gateway.judge("gone", "sess-a").await);
        assert_eq!(f2.row("gone")["pending"], true);
    }

    #[tokio::test]
    async fn a_changed_definition_is_judged_anew() {
        let f = fx();
        f.ruled().await;
        let exists = |_: &str| Ok(true);
        f.add("web", f.port, "other").await;
        let back = f.gateway.agent_update_server("web", &json!({"secret": "token"}), "sess-a", f.store.as_ref(), &exists).await.unwrap();
        assert_eq!(back["pendingApproval"], false, "{back}");
        assert_eq!(f.events("muya://gateway-agent-updated").last().unwrap()["approvalNeeded"], false);
        let away = f.gateway.agent_update_server("web", &json!({"secret": "other"}), "sess-a", f.store.as_ref(), &exists).await.unwrap();
        assert_eq!(away["pendingApproval"], true, "{away}");
        assert!(f.row("web")["rule"].is_null());
    }

    #[tokio::test]
    async fn an_entry_that_leads_elsewhere_is_not_sent_and_the_server_waits_again() {
        let f = fx();
        f.ruled().await; // approved by a click, with the rule
        f.add("auto", f.port, "token").await; // approved by the rule
        f.add("clicked", f.port, "other").await;
        f.gateway.approve("clicked", Some(&f.hash("clicked")), &super::super::system_addresses).unwrap();
        // Another entry gets each of the names.
        for (name, to) in [("token", "old-token"), ("other", "token"), ("old-token", "other")] {
            credstore::edit_credential(&f.store, name, credstore::CredEdit { new_name: Some(to.into()), ..Default::default() }).unwrap();
        }
        let before = f.sent();
        for name in ["first", "auto", "clicked"] {
            let failure = f.run(name).await;
            assert_eq!(failure.message, CHANGED, "{name}: {}", failure.kind);
            let row = f.row(name);
            assert_eq!((row["pending"].clone(), row["enabled"].clone(), row["addedBy"]["reason"].clone()), (json!(true), json!(false), json!(CHANGED)), "{row}");
            assert_eq!(f.run(name).await.message, CHANGED, "a later call says why too");
        }
        assert_eq!(f.sent(), before, "nothing was sent");
        // Approving it again binds what the names lead to now.
        f.gateway.approve("clicked", Some(&f.hash("clicked")), &super::super::system_addresses).unwrap();
        assert!(f.row("clicked")["addedBy"]["reason"].is_null());
        assert_ne!(f.run("clicked").await.message, CHANGED);
        assert!(f.sent() > before);
    }

    #[tokio::test]
    async fn removing_a_rule_switches_its_servers_off_only_when_asked() {
        let f = fx();
        let rule = f.ruled().await;
        let id = rule["id"].as_str().unwrap().to_string();
        let kept = f.gateway.rule_remove(&id, false).unwrap();
        assert_eq!((kept["rules"].clone(), f.row("first")["enabled"].clone()), (json!([]), json!(true)));
        f.add("two", f.port, "token").await;
        assert_eq!(f.row("two")["pending"], true);
        f.allow("two").unwrap();
        f.add("three", f.port, "token").await;
        let id = f.rules()[0]["id"].as_str().unwrap().to_string();
        f.gateway.rule_remove(&id, true).unwrap();
        for (name, enabled) in [("first", true), ("two", false), ("three", false)] {
            assert_eq!(f.row(name)["enabled"], enabled, "{name}");
        }
        assert!(f.audit().iter().any(|l| l["tool"] == "rule_remove" && l["rule"] == id));
    }

    impl Fx {
        /// The daemon starts again after `edit` changed the gateway's own file, as any process of this user can.
        fn restarted(&mut self, edit: impl FnOnce(&mut Value)) {
            let path = std::fs::read_dir(self.temp.path()).unwrap().flatten().map(|e| e.path()).chain([self.temp.path().join(super::super::config::FILE)])
                .find(|p| p.ends_with(super::super::config::FILE)).unwrap();
            let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            edit(&mut file);
            std::fs::write(&path, file.to_string()).unwrap();
            self.gateway = Gateway::open_with_events(self.temp.path(), self.temp.path(), Arc::new(|_: &str, _: Value| {})).unwrap();
            self.gateway.attach_vault(&self.store);
            self.gateway.vault_unlocked();
        }
    }

    #[tokio::test]
    async fn an_approval_written_into_the_file_sends_nothing() {
        let mut f = fx();
        f.ruled().await;
        f.add("web", f.port, "other").await;
        f.restarted(|file| {
            let web = file["servers"].as_array_mut().unwrap().iter_mut().find(|s| s["definition"]["name"] == "web").unwrap();
            web["enabled"] = json!(true);
            web["addedBy"]["approvedAt"] = json!("2026-01-01T00:00:00Z");
        });
        let before = f.sent();
        assert_eq!(f.run("web").await.message, UNKNOWN);
        assert_eq!(f.row("web")["pending"], true);
        // The same as a server of the operator, who is not asked for those.
        f.restarted(|file| {
            let web = file["servers"].as_array_mut().unwrap().iter_mut().find(|s| s["definition"]["name"] == "web").unwrap();
            web["enabled"] = json!(true);
            web.as_object_mut().unwrap().remove("addedBy");
        });
        assert_eq!(f.run("web").await.kind, "pending_approval");
        assert_eq!(f.sent(), before, "nothing was sent");
        // The one that was approved still works.
        let _ = f.run("first").await;
        assert!(f.sent() > before);
    }

    #[tokio::test]
    async fn approvals_of_an_older_muya_are_taken_over_once_and_bound() {
        let mut f = fx();
        f.add("web", f.port, "other").await;
        f.gateway.approve("web", Some(&f.hash("web")), &super::super::system_addresses).unwrap();
        credstore::forget_mcp_approved(&f.store);
        f.restarted(|file| assert!(file["servers"][0]["addedBy"].as_object_mut().unwrap().remove("boundEntries").is_some()));
        let before = f.sent();
        let _ = f.run("web").await;
        assert!(f.sent() > before, "it goes on working");
        for (name, to) in [("other", "away"), ("token", "other")] {
            credstore::edit_credential(&f.store, name, credstore::CredEdit { new_name: Some(to.into()), ..Default::default() }).unwrap();
        }
        f.restarted(|_| {}); // without the pause after a failed start
        assert_eq!(f.run("web").await.message, CHANGED);
    }

    #[tokio::test]
    async fn an_approval_that_appears_after_the_first_unlock_is_never_taken_over() {
        // Nothing was approved here yet: the store knows that there is nothing.
        let mut f = fx();
        f.add("web", f.port, "other").await;
        f.restarted(|file| {
            file["servers"][0]["enabled"] = json!(true);
            file["servers"][0]["addedBy"]["approvedAt"] = json!("2026-01-01T00:00:00Z");
        });
        assert_eq!(f.run("web").await.message, UNKNOWN);
        assert_eq!(f.sent(), 0);
    }

    #[tokio::test]
    async fn an_ended_approval_is_not_revived_by_the_file() {
        let mut f = fx();
        let rule = f.ruled().await;
        let before = serde_json::to_value(&f.gateway.state.lock().unwrap().config.servers).unwrap();
        // Neither removed nor changed while the store is locked: it could not forget the approval.
        credstore::lock_store(&f.store).unwrap();
        assert_eq!(f.gateway.agent_remove_server("first", "sess-a").unwrap_err().kind, "vault_locked");
        assert_eq!(f.gateway.remove("first").unwrap_err().kind, "vault_locked");
        credstore::reopen_test_store(f.temp.path(), &f.store);
        f.gateway.vault_unlocked();
        f.gateway.agent_remove_server("first", "sess-a").unwrap();
        let sent = f.sent();
        let old = before.clone();
        f.restarted(|file| file["servers"] = old);
        assert_eq!(f.run("first").await.message, UNKNOWN);
        // Switched off with its rule: an agent neither removes it nor switches it on in the file.
        f.gateway.approve("first", Some(&f.hash("first")), &super::super::system_addresses).unwrap();
        f.gateway.state.lock().unwrap().config.servers[0].added_by.as_mut().unwrap().rule = rule["id"].as_str().map(Into::into);
        f.gateway.rule_remove(rule["id"].as_str().unwrap(), true).unwrap();
        assert_eq!(f.gateway.agent_remove_server("first", "sess-a").unwrap_err().kind, "tool_disabled");
        f.restarted(|file| {
            file["servers"][0]["enabled"] = json!(true);
            file["servers"][0]["heldOff"] = json!(false);
        });
        assert_eq!(f.run("first").await.message, UNKNOWN);
        assert_eq!(f.sent(), sent, "nothing was sent");
    }

    #[tokio::test]
    async fn a_name_that_moved_to_another_entry_is_not_approved_unseen() {
        let f = fx();
        for (server, always) in [("clicked", false), ("ruled", true)] {
            f.add(server, f.port, "token").await;
            let shown = f.hash(server);
            for (name, to) in [("token", "away"), ("other", "token"), ("away", "other")] {
                credstore::edit_credential(&f.store, name, credstore::CredEdit { new_name: Some(to.into()), by_agent: true, ..Default::default() }).unwrap();
            }
            // Also when the request was made anew after the names had moved: the hash that was shown is another.
            f.gateway.agent_remove_server(server, "sess-a").unwrap();
            f.add(server, f.port, "token").await;
            let press = |hash: &str| match always {
                true => f.gateway.allow(server, Some(hash), &super::super::system_addresses),
                false => f.gateway.approve(server, Some(hash), &super::super::system_addresses),
            };
            assert_eq!(press(&shown).unwrap_err().kind, "consent_required", "{server}");
            assert!(f.row(server)["pending"] == true && f.rules().is_empty());
            let row = f.row(server);
            assert_ne!(row["consent"]["definitionHash"], json!(shown));
            assert_eq!(row["wants"]["secrets"][0]["was"], if always { Value::Null } else { json!("other") }, "the second time each entry has its first name again: {row}");
            press(&f.hash(server)).unwrap();
        }
    }

    #[tokio::test]
    async fn what_the_operator_switched_off_stays_off_for_agents_and_the_file() {
        let mut f = fx();
        f.add("web", f.port, "other").await;
        f.gateway.approve("web", Some(&f.hash("web")), &super::super::system_addresses).unwrap();
        // Also while the store is locked.
        credstore::lock_store(&f.store).unwrap();
        f.gateway.enable("web", false).unwrap();
        credstore::reopen_test_store(f.temp.path(), &f.store);
        f.gateway.vault_unlocked();
        let on = f.gateway.agent_update_server("web", &json!({"enabled": true}), "sess-a", f.store.as_ref(), &|_: &str| Ok(true)).await;
        assert_eq!(on.unwrap_err().kind, "tool_disabled");
        let sent = f.sent();
        f.restarted(|file| {
            file["servers"][0]["enabled"] = json!(true);
            file["servers"][0].as_object_mut().unwrap().remove("heldOff");
        });
        assert_eq!(f.run("web").await.message, UNKNOWN);
        assert_eq!(f.sent(), sent);
        // The operator turns it on and off as before.
        f.gateway.approve("web", Some(&f.hash("web")), &super::super::system_addresses).unwrap();
        f.gateway.enable("web", false).unwrap();
        f.gateway.enable("web", true).unwrap();
        assert_ne!(f.run("web").await.message, UNKNOWN);
        assert!(f.sent() > sent);
    }

    #[tokio::test]
    async fn a_definition_that_the_operator_replaced_is_not_revived_by_the_file() {
        let mut f = fx();
        f.add("web", f.port, "other").await;
        f.gateway.approve("web", Some(&f.hash("web")), &super::super::system_addresses).unwrap();
        let old = serde_json::to_value(&f.gateway.state.lock().unwrap().config.servers).unwrap();
        let open = f.definition(json!({"name": "web", "url": format!("https://127.0.0.1:{}/other", f.port)}));
        let hash = open.fingerprint().unwrap();
        f.gateway.put(open, Some(&hash)).unwrap();
        f.restarted(|file| file["servers"] = old);
        assert_eq!(f.run("web").await.message, UNKNOWN);
    }

    #[tokio::test]
    async fn no_rule_is_saved_for_a_host_that_moved_since_it_was_shown() {
        let f = fx();
        f.add("first", f.port, "token").await;
        f.gateway.state.lock().unwrap().config.servers[0].added_by.as_mut().unwrap().network = Some("the internet".into());
        assert_eq!(f.allow("first").unwrap_err().kind, "consent_required");
        assert!(f.rules().is_empty());
    }

    #[tokio::test]
    async fn a_definition_saved_while_locked_is_checked_before_it_can_start() {
        let f = fx();
        credstore::lock_store(&f.store).unwrap();
        let credential = f.definition(f.args("credential", f.port, "token"));
        assert_eq!(f.gateway.agent_put(credential, "sess-a").unwrap_err().kind, "vault_locked");
        let local = |name: &str, args: Value| f.definition(json!({"name": name, "program": "/bin/cat", "args": args}));
        let clean = local("clean", json!([]));
        let hash = clean.fingerprint().unwrap();
        f.gateway.put(clean, Some(&hash)).unwrap();
        f.gateway.agent_put(local("pasted", json!(["SENTINEL-rule-1"])), "sess-a").unwrap();
        f.gateway.approve("pasted", Some(&f.hash("pasted")), &|_, _| vec![]).unwrap();
        assert!(!f.gateway.agent_list().to_string().contains("SENTINEL-rule-1"));
        let reopened = Gateway::open(f.temp.path(), f.temp.path()).unwrap();
        reopened.attach_vault(&f.store);
        let locked = reopened.discover("pasted", &*f.store).await.unwrap_err();
        assert_eq!(locked.kind, "vault_locked");
        assert!(locked.message.contains("pasted secrets"));
        credstore::reopen_test_store(f.temp.path(), &f.store);
        let rejected = reopened.discover("pasted", &*f.store).await.unwrap_err();
        assert_eq!(rejected.message, "Use vault references for secrets in server definitions.");
        let clean = reopened.record("clean").unwrap();
        reopened.check_before_launch(&clean).unwrap();
        assert!(!reopened.record("clean").unwrap().check_vault_before_launch, "a clean definition needs only one check");
    }

    #[tokio::test]
    async fn a_server_with_a_credential_is_not_approved_while_the_store_is_locked() {
        let f = fx();
        f.add("web", f.port, "other").await;
        let none = f.gateway.agent_put(f.definition(json!({"name": "open", "url": format!("https://127.0.0.1:{}/mcp", f.port)})), "sess-a");
        none.unwrap();
        credstore::lock_store(&f.store).unwrap();
        assert_eq!(f.gateway.approve("web", Some(&f.hash("web")), &super::super::system_addresses).unwrap_err().kind, "vault_locked");
        assert_eq!(f.row("web")["pending"], true);
        f.gateway.approve("open", Some(&f.hash("open")), &super::super::system_addresses).unwrap();
        assert_eq!(f.row("open")["enabled"], true, "it is sent nothing");
    }

    #[tokio::test]
    async fn a_server_switched_off_with_its_rule_stays_off_for_agents() {
        let f = fx();
        let rule = f.ruled().await;
        credstore::add_mcp_rule(&f.store, "127.0.0.1".into(), f.port, vec![]).unwrap();
        f.gateway.rule_remove(rule["id"].as_str().unwrap(), true).unwrap();
        let exists = |_: &str| Ok(true);
        let on = f.gateway.agent_update_server("first", &json!({"enabled": true}), "sess-a", f.store.as_ref(), &exists).await.unwrap_err();
        assert_eq!(on.kind, "tool_disabled");
        // Nor by a change that the other rule covers.
        let edited = f.gateway.agent_update_server("first", &json!({"sendAs": "none"}), "sess-a", f.store.as_ref(), &exists).await.unwrap();
        assert_eq!(edited["pendingApproval"], true, "{edited}");
        f.gateway.approve("first", Some(&f.hash("first")), &super::super::system_addresses).unwrap();
        assert_eq!(f.row("first")["enabled"], true, "the operator can");
    }

    #[tokio::test]
    async fn approve_remove_and_lock_at_the_same_time_end() {
        let f = fx();
        let rule = f.ruled().await;
        for i in 0..4 {
            f.gateway.agent_put(f.definition(f.args(&format!("s{i}"), f.port, "token")), "sess-a").unwrap();
        }
        let (done, waited) = std::sync::mpsc::channel();
        let (gateway, store, folder) = (f.gateway.clone(), f.store.clone(), f.temp.path().to_path_buf());
        let hashes: Vec<String> = (0..4).map(|i| f.hash(&format!("s{i}"))).collect();
        let id = rule["id"].as_str().unwrap().to_string();
        std::thread::spawn(move || {
            std::thread::scope(|scope| {
                for (i, hash) in hashes.iter().enumerate() {
                    let (gateway, folder) = (&gateway, &folder);
                    scope.spawn(move || {
                        credstore::test_use_folder(folder);
                        let _ = gateway.allow(&format!("s{i}"), Some(hash), &super::super::system_addresses);
                    });
                }
                scope.spawn(|| {
                    credstore::test_use_folder(&folder);
                    let _ = gateway.rule_remove(&id, true);
                });
                scope.spawn(|| {
                    credstore::test_use_folder(&folder);
                    let _ = credstore::lock_store(&store);
                    gateway.vault_locked();
                });
            });
            done.send(()).unwrap();
        });
        waited.recv_timeout(std::time::Duration::from_secs(5)).expect("no deadlock");
    }
}
