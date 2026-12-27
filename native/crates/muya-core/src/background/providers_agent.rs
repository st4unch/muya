//! What a tab agent may do with model providers (docs/prd-agent-model-providers.md §7.2): propose one, which then
//! waits for the operator, and list what there is. A child of `providers`, so it shares the store's lock and file.

use super::*;
use crate::background::shown;
use std::time::Duration;

pub const MAX_WAITING: usize = 8;
pub const MAX_WAITING_PER_SESSION: usize = 3;
const MAX_NOTE: usize = 200;
/// The least time between two changes of a waiting proposal by one session.
const CHANGE_EVERY: Duration = Duration::from_secs(10);
/// How often one waiting proposal can be changed; after that only the operator's decision moves it.
const MAX_CHANGES: u8 = 5;

const ARGS: [&str; 8] = ["name", "api", "url", "models", "auth", "headerNames", "note", "secret"];
/// Argument names under which a secret would arrive.
const SECRET_ARGS: [&str; 9] = ["key", "apikey", "api_key", "token", "password", "headers", "authorization", "keyfrom", "credential"];
const KEY_STARTS: [&str; 17] =
    ["sk-", "sk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "AKIA", "ASIA", "AIza", "hf_", "Bearer ", "Basic ", "-----BEGIN"];
/// Inside a longer text a word counts only when it is long enough to be a key, so that ordinary words pass.
const WORD_KEY: usize = 12;
/// What parts two words; a key may stand after any of these.
const BREAKS: &str = "\"'`=,;:()[]{}<>?&/#@|";
/// Also parts of names and keys, so a key after one is known by its body only.
const JOINS: &str = ".-_*!%+~\\";
pub(super) const NEVER: &str = "LOOKS_LIKE_A_KEY: Never send a key or header value. Name the Password Store entry that holds the key in `secret` (add_secret stores one), or leave it out and the operator enters it.";

/// A proposal that was stored.
#[derive(Debug)]
pub struct Proposed {
    pub id: String,
    pub name: String,
    pub session: String,
    /// A new proposal: worth a notification. A change of a waiting one only refreshes what is shown.
    pub news: bool,
}

/// The arguments of a call: the server, and the Password Store entry that is named for it.
pub(super) struct Wish {
    pub draft: Draft,
    pub secret: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Draft {
    name: String,
    api: String,
    url: String,
    pub models: Option<Vec<DraftModel>>,
    pub auth: Option<String>,
    pub header_names: Option<Vec<String>>,
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DraftModel {
    id: String,
    context_window: Option<u64>,
    max_tokens: Option<u64>,
}

fn signed_token(word: &str) -> bool {
    let parts: Vec<&str> = word.split('.').collect();
    parts.len() == 3 && parts[0].starts_with("eyJ") && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'='))
}

/// Whether what follows a prefix, written in any case, could be the rest of a key. Model ids and host names that
/// only begin alike have shorter parts than a key has.
fn key_body(prefix: &str, after: &str) -> bool {
    let run = |extra: &str| -> String { after.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || extra.contains(*c)).collect() };
    let digit = |s: &str| s.bytes().any(|b| b.is_ascii_digit());
    let upper = |s: &str| s.bytes().any(|b| b.is_ascii_uppercase());
    let lower = |s: &str| s.bytes().any(|b| b.is_ascii_lowercase());
    match prefix {
        "-----BEGIN" => true,
        "Bearer " | "Basic " => {
            let token = run(if prefix == "Basic " { "+/=" } else { "+/=-._~" });
            token.len() >= WORD_KEY && digit(&token)
        }
        // An AWS key id has exactly 16 more.
        "AKIA" | "ASIA" => {
            let id = run("");
            id.len() == 16 && (digit(&id) || !lower(&id))
        }
        // No name begins like these, so the body counts as a whole: its own marks may cut it into short parts.
        "ghp_" | "gho_" | "ghs_" | "github_pat_" | "glpat-" | "xoxb-" | "xoxp-" | "AIza" => {
            let body = run("-_");
            body.len() >= 20 && (digit(&body) || (upper(&body) && lower(&body)))
        }
        _ => {
            let body = run("-_");
            body.split(['-', '_']).any(|part| part.len() >= 16 && (digit(part) || (upper(part) && lower(part))))
                || (body.len() >= 32 && digit(&body) && upper(&body) && lower(&body))
        }
    }
}

/// A prefix or a signed token at the start of the text or after a mark, whatever the case of the prefix.
fn key_inside(text: &str) -> bool {
    let mut before = None;
    text.char_indices().any(|(at, c)| {
        let starts = before.replace(c).is_none_or(|b: char| b.is_whitespace() || BREAKS.contains(b) || JOINS.contains(b));
        if !starts {
            return false;
        }
        let rest = &text[at..];
        let token = || rest.chars().take_while(|c| c.is_ascii_alphanumeric() || "-_=.".contains(*c)).collect::<String>();
        rest.starts_with("eyJ") && signed_token(token().trim_end_matches('.'))
            || KEY_STARTS.iter().any(|p| rest.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p)) && key_body(p, &rest[p.len()..]))
    })
}

/// Whether a text holds something with the form of a key, as a whole or as a word of it.
fn holds_key(text: &str) -> bool {
    let whole = text.trim_start();
    if KEY_STARTS.iter().any(|p| whole.starts_with(p)) || signed_token(whole.trim_end()) || text.to_ascii_uppercase().contains("-----BEGIN") || key_inside(text) {
        return true;
    }
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || BREAKS.contains(c)).filter(|w| !w.is_empty()).collect();
    words.iter().any(|w| (w.len() >= WORD_KEY && KEY_STARTS.iter().any(|p| w.starts_with(p))) || signed_token(w))
        // "Bearer <token>" is two words.
        || words.windows(2).any(|w| matches!(w[0], "Bearer" | "Basic") && w[1].len() >= WORD_KEY && w[1].bytes().any(|b| b.is_ascii_digit()))
}

/// Every text of the arguments, names included, as sent and as it would be stored.
fn any_key(v: &Value) -> bool {
    let bad = |s: &str| holds_key(s) || holds_key(&shown(s, usize::MAX));
    match v {
        Value::String(s) => bad(s),
        Value::Array(all) => all.iter().any(any_key),
        Value::Object(map) => map.iter().any(|(k, v)| bad(k) || any_key(v)),
        _ => false,
    }
}

/// The arguments as a draft. No error repeats what was sent.
pub(super) fn read(args: &Value) -> Result<Wish, String> {
    let mut args = args.clone();
    let Some(map) = args.as_object_mut() else { return Err(fail("BAD_FIELD", "The arguments must be an object.")) };
    // Looked up by its exact name before anything judges its form: an entry may be called `sk-something`.
    let secret = match map.remove("secret") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(crate::secret_refs::unwrap_name(s.trim()).to_string()),
        Some(_) => return Err(fail("BAD_FIELD", "`secret` is the name of one Password Store entry.")),
    };
    let map = &*map;
    if map.keys().any(|k| SECRET_ARGS.contains(&k.to_ascii_lowercase().as_str())) || map.iter().any(|(k, v)| holds_key(k) || any_key(v)) {
        return Err(NEVER.into());
    }
    if map.keys().any(|k| !ARGS.contains(&k.as_str())) {
        return Err(fail("BAD_FIELD", format_args!("There is an argument that model_provider_propose does not have. It takes {}.", ARGS.join(", "))));
    }
    let draft = serde_json::from_value(args).map_err(|_| {
        fail("BAD_FIELD", "name, api and url are texts, models is a list of {id, contextWindow?, maxTokens?}, headerNames a list of names, note a text.")
    })?;
    Ok(Wish { draft, secret })
}

pub(super) fn looks_like_key(text: &str) -> bool {
    holds_key(text)
}

/// The record a draft stands for, maybe still without models. Nothing is looked up: the address is resolved when the operator asks for it.
pub(super) fn record(d: Draft, session: &str, label: &str) -> Result<Provider, String> {
    let header_names = d.header_names.unwrap_or_default();
    if header_names.iter().any(|n| !header_allowed(&n.trim().to_ascii_lowercase(), "x")) {
        return Err(bad("headerNames", "holds names of headers that may be sent, without their values."));
    }
    let models = d.models.unwrap_or_default().into_iter().map(|m| ModelIn { id: m.id, context_window: m.context_window, max_tokens: m.max_tokens, ..Default::default() }).collect();
    let patch = Patch {
        name: Some(shown(&d.name, MAX_NAME)),
        api: Some(d.api),
        base_url: Some(d.url),
        auth: d.auth,
        header_names: Some(header_names),
        models: Some(models),
        source: Some("agent".into()),
        ..Default::default()
    };
    let mut p = draft(None, &patch).map_err(|e| e.replace("\"baseUrl\"", "\"url\""))?;
    let url = Url::parse(&p.base_url).map_err(|_| bad("url", "is not a web address."))?;
    if url.query_pairs().any(|(name, value)| credential_param(&name) || holds_key(&value)) {
        return Err(NEVER.into());
    }
    if url.host_str().and_then(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().ok()).is_some_and(denied) {
        return Err(bad("url", "is an address Muya never connects to."));
    }
    p.approval = Approval::Pending;
    let note = shown(d.note.as_deref().unwrap_or_default(), MAX_NOTE);
    p.proposed_by = Some(ProposedBy { session: shown(label, MAX_NAME), at: p.created_at, note, by: session.into(), changes: 0 });
    // What a start would reject in the file must never reach it.
    check_record(&p, true)?;
    Ok(p)
}

/// The same proposal again: nothing the operator looks at differs.
fn same_as(a: &Provider, b: &Provider) -> bool {
    let of = |p: &Provider| (p.name.clone(), destination(p), p.models.clone(), p.suggested_secret.clone(), p.proposed_by.as_ref().map(|by| by.note.clone()));
    of(a) == of(b)
}

impl Providers {
    /// `model_provider_propose` of the verified tab `session`; `label` is the tab's name. Stored as waiting; it changes no
    /// other provider, and nothing is sent or looked up.
    #[cfg(test)]
    pub fn propose(&self, args: &Value, session: &str, label: &str) -> Result<Proposed, String> {
        let who = Adder { owner: session.into(), label: label.into(), caller: session.into(), list: None };
        match self.plan(args, &who)? {
            Planned::Proposed(p) => Ok(p),
            _ => Err("not a proposal".into()),
        }
    }

    /// `adds`: agents may add providers on their own here, so naming an entry would have been a check at once.
    pub(super) fn propose_draft(&self, d: Draft, entry: Option<String>, adds: bool, who: &Adder) -> Result<Proposed, String> {
        // An agent the operator started has no session: it is told apart by itself.
        let session: &str = if who.owner.is_empty() { &who.caller } else { &who.owner };
        let mut new = record(d, session, &who.label)?;
        // Before the operator approved it no server is contacted, not even for its list of models.
        if new.models.is_empty() {
            let why = if adds { "Without `secret` this is only a proposal to the operator" } else { "The operator approves model providers here" };
            return Err(bad("models", format_args!("needs at least one model id. {why}, so Muya does not contact the server first and has no list to choose from: name the ids to use in `models`.")));
        }
        new.suggested_secret = entry;
        let mut g = self.lock();
        self.prune(&mut g);
        let wanted = new.name.to_lowercase();
        let by_this = |p: &Provider| p.approval == Approval::Pending && p.proposed_by.as_ref().is_some_and(|b| b.by == session);
        let replaced = g.saved.providers.iter().find(|p| by_this(p) && p.name.to_lowercase() == wanted).cloned();
        if g.saved.providers.iter().any(|p| replaced.as_ref().is_none_or(|r| r.id != p.id) && p.name.to_lowercase() == wanted) {
            return Err(fail("NAME_TAKEN", "A provider with this name already exists (names ignore case). Choose another name."));
        }
        match &replaced {
            Some(old) => {
                new.id = old.id.clone();
                new.created_at = old.created_at;
                new.changed_at = new.changed_at.max(old.changed_at + 1);
                check_record(&new, true)?;
            }
            None => {
                let waiting = |of_one: bool| g.saved.providers.iter().filter(|p| p.approval == Approval::Pending && (!of_one || by_this(p))).count();
                if waiting(true) >= MAX_WAITING_PER_SESSION {
                    return Err(fail("LIMIT", format_args!("{MAX_WAITING_PER_SESSION} proposals of this session already wait for the operator.")));
                }
                if waiting(false) >= MAX_WAITING {
                    return Err(fail("LIMIT", format_args!("{MAX_WAITING} proposals already wait for the operator.")));
                }
                if g.saved.providers.len() >= MAX_PROVIDERS {
                    return Err(fail("LIMIT", format_args!("There can be at most {MAX_PROVIDERS} providers.")));
                }
                while g.saved.providers.iter().any(|p| p.id == new.id) {
                    new.id = new_provider_id(&new.name);
                }
            }
        }
        // The same again changes nothing: no new `rev`, audit line or event.
        if let Some(old) = replaced.as_ref().filter(|old| same_as(old, &new)) {
            let label = old.proposed_by.as_ref().map(|b| b.session.clone()).unwrap_or_default();
            return Ok(Proposed { id: old.id.clone(), name: old.name.clone(), session: label, news: false });
        }
        if let Some(old) = &replaced {
            let made = old.proposed_by.as_ref().map_or(0, |b| b.changes);
            if made >= MAX_CHANGES {
                return Err(fail("LIMIT", format_args!("This waiting proposal was already changed {MAX_CHANGES} times. It waits for the operator.")));
            }
            if let Some(by) = &mut new.proposed_by {
                by.changes = made + 1;
            }
        }
        #[allow(unused_mut)]
        let mut now = Instant::now();
        #[cfg(test)]
        {
            now += g.skew;
        }
        if replaced.is_some() && g.changed_proposals.get(session).is_some_and(|at| now.duration_since(*at) < CHANGE_EVERY) {
            return Err(fail("LIMIT", "A waiting proposal can be changed once every 10 seconds. Wait a moment and send it again."));
        }
        let mut next = g.saved.clone();
        match next.providers.iter_mut().find(|p| p.id == new.id) {
            Some(slot) => *slot = new.clone(),
            None => next.providers.push(new.clone()),
        }
        self.commit(&mut g, next)?;
        if replaced.is_some() {
            g.changed_proposals.retain(|_, at| now.duration_since(*at) < CHANGE_EVERY);
            g.changed_proposals.insert(session.into(), now);
        }
        let mut fields = vec!["name", "api", "baseUrl", "auth", "headerNames", "models"];
        if new.proposed_by.as_ref().is_some_and(|b| !b.note.is_empty()) {
            fields.push("note");
        }
        self.audit("propose", &new.id, &fields, session, false);
        drop(g);
        self.done();
        let label = new.proposed_by.map(|b| b.session).unwrap_or_default();
        Ok(Proposed { id: new.id, name: new.name, session: label, news: replaced.is_none() })
    }

    /// The providers of `background_agent_models`: model names and states, no address and nothing about a key beyond the state.
    /// Only what an agent of `owner` may use.
    pub fn agent_list(&self, owner: &str) -> Value {
        let mut g = self.lock();
        self.prune(&mut g);
        let all: Vec<Value> = g
            .saved
            .providers
            .iter()
            .filter(|p| p.may_use(owner))
            .map(|p| json!({"lastTest": test_state(p), "addedByAgent": p.added_by.is_some(), "models": p.models.iter().map(|m| format!("{}/{}", p.id, m.id)).collect::<Vec<_>>(), "state": self.state(&g, p)}))
            .collect();
        json!({ "providers": all })
    }
}

fn test_state(p: &Provider) -> &'static str {
    let Some(checks) = p.last_test.as_ref().and_then(|t| t["checks"].as_array()) else { return "none" };
    let is = |n: u64, outcome: &str| checks.iter().any(|c| c["check"] == n && c["outcome"] == outcome);
    if is(2, "passed") && is(3, "passed") && !is(4, "failed") { "passed" } else { "failed" }
}
