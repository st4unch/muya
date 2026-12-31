//! Per-server tool policies (docs/prd-mcp-layout.md, "per-server tools"): validation, the effective view,
//! enforcement in `run`, approvals, stale identities and persistence. The server in these tests never starts
//! (its command does not exist): everything under test happens before a call would reach it. The call that does
//! reach a real downstream server is counted in muyad's `tool_policies` integration test.

use super::*;
use std::os::unix::fs::PermissionsExt;

type Events = Arc<Mutex<Vec<(String, Value)>>>;

struct Rig {
    state: tempfile::TempDir,
    home: tempfile::TempDir,
    gateway: Arc<Gateway>,
    events: Events,
}

struct Open;
impl VaultAccess for Open {
    fn unlocked(&self) -> bool {
        true
    }
    fn secret(&self, _: &str) -> Result<Zeroizing<String>> {
        Err(Failure::new("auth_required", "no"))
    }
    fn redactions(&self) -> Vec<Secret> {
        vec![]
    }
}

fn tool(name: &str, properties: Value) -> CatalogEntry {
    CatalogEntry {
        id: format!("fx.{name}"),
        server: "fx".into(),
        name: name.into(),
        description: format!("Original {name}"),
        input_schema: json!({"type":"object","properties":properties,"additionalProperties":false}),
        read_only: false,
        destructive: None,
        group: "fx".into(),
    }
}

fn tools() -> Vec<CatalogEntry> {
    vec![
        tool(
            "echo",
            json!({
                "text": {"type": "string"},
                "count": {"type": "integer", "minimum": 0},
                "verbose": {"type": "boolean"},
                "api_token": {"type": "string"},
                "pw": {"type": "string", "writeOnly": true},
                "pin": {"type": "string", "format": "password"}
            }),
        ),
        tool("other", json!({"q": {"type": "string"}})),
        tool("third", json!({})),
    ]
}

fn definition(args: &[&str]) -> Definition {
    serde_json::from_value(json!({
        "name": "fx", "kind": "stdio", "command": "/nonexistent/muya-test-server", "args": args,
        "sandbox": {"enabled": true, "paths": []}
    }))
    .unwrap()
}

fn seed(dir: &Path, definition: Definition, relay: bool) {
    let mut store = Store::default();
    let hash = definition.fingerprint().unwrap();
    store.servers.push(Record {
        definition,
        consent: Consent {
            at: "2026-01-01T00:00:00Z".into(),
            definition_hash: hash,
        },
        enabled: true,
        check_vault_before_launch: false,
        client_relay: relay,
        search_inside: false,
        tools: tools(),
        added_by: None,
        held_off: false,
    });
    config::save(&dir.join(config::FILE), &store).unwrap();
}

fn open(state: &Path, home: &Path) -> (Arc<Gateway>, Events) {
    let events: Events = Default::default();
    let sink = events.clone();
    let gateway = Gateway::open_with_events(
        state,
        home,
        Arc::new(move |name, payload| sink.lock().unwrap().push((name.to_owned(), payload))),
    )
    .unwrap();
    (gateway, events)
}

fn rig_with(relay: bool) -> Rig {
    let state = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    seed(state.path(), definition(&["one"]), relay);
    let (gateway, events) = open(state.path(), home.path());
    Rig {
        state,
        home,
        gateway,
        events,
    }
}

fn rig() -> Rig {
    rig_with(false)
}

impl Rig {
    fn save(&self, tool: &str, policy: Value) -> Result<Value> {
        self.gateway.tool_policy_save("fx", tool, &policy)
    }

    fn view_ids(&self) -> Vec<String> {
        let text = fs::read_to_string(self.home.path().join(config::VIEW)).unwrap();
        let view: Value = serde_json::from_str(&text).unwrap();
        view["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn entry_ids(&self) -> Vec<String> {
        self.gateway.entries().into_iter().map(|e| e.id).collect()
    }

    fn reopen(&self) -> Arc<Gateway> {
        open(self.state.path(), self.home.path()).0
    }

    async fn wait_pending(&self) -> Value {
        for _ in 0..200 {
            if let Some(call) = self.gateway.calls_pending()["calls"]
                .as_array()
                .and_then(|c| c.first())
                .cloned()
            {
                return call;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no call is waiting for the operator");
    }

    fn spawn_run(&self, id: &str, arguments: Value) -> tokio::task::JoinHandle<Audited> {
        let gateway = self.gateway.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            gateway
                .run_audited(&id, &arguments, &Open, false, "sess-A")
                .await
        })
    }
}

fn kind(error: Failure) -> &'static str {
    error.kind
}

#[test]
fn an_alias_must_be_unique_and_well_formed() {
    let rig = rig();
    let err = |policy: Value| rig.save("echo", policy).unwrap_err();
    // Another tool's original name, an alias of another tool, and a malformed alias are all refused.
    assert!(err(json!({"alias": "other"}))
        .message
        .contains("already the name of a tool"));
    rig.save("other", json!({"alias": "lookup"})).unwrap();
    assert!(err(json!({"alias": "lookup"}))
        .message
        .contains("already used by another tool"));
    for alias in ["has space", "dot.ted", &"x".repeat(65), "né"] {
        assert_eq!(err(json!({"alias": alias})).kind, "bad", "{alias}");
    }
    // An alias equal to the tool's own name is no alias at all.
    let saved = rig
        .save("echo", json!({"alias": "echo", "ask": true}))
        .unwrap();
    assert_eq!(saved["alias"], Value::Null);
    assert_eq!(saved["effectiveName"], "echo");
    // The same alias may be saved again for the tool that owns it.
    rig.save("other", json!({"alias": "lookup", "ask": true}))
        .unwrap();
    assert!(err(json!({"description": "x".repeat(4097)}))
        .message
        .contains("longer than 4096"));
    assert_eq!(
        rig.save("nope", json!({"enabled": false}))
            .unwrap_err()
            .kind,
        "bad"
    );
}

#[test]
fn defaults_are_checked_against_the_schema_and_never_hold_credentials() {
    let rig = rig();
    let refused = |defaults: Value, needle: &str| {
        let error = rig.save("echo", json!({"defaults": defaults})).unwrap_err();
        assert_eq!(error.kind, "bad");
        assert!(
            error.message.contains(needle),
            "{}: {}",
            needle,
            error.message
        );
    };
    refused(json!({"api_token": "x"}), "credential");
    refused(json!({"pw": "x"}), "credential");
    refused(json!({"pin": "1234"}), "credential");
    refused(json!({"missing": 1}), "not a parameter");
    refused(json!({"count": -1}), "does not match the tool schema");
    refused(json!({"count": "three"}), "does not match the tool schema");
    refused(
        json!({"text": "use {{muya-secret:my-key}} here"}),
        "placeholder",
    );
    let saved = rig
        .save(
            "echo",
            json!({"defaults": {"text": "hi", "count": 0, "verbose": false}}),
        )
        .unwrap();
    assert_eq!(
        saved["defaults"],
        json!({"text": "hi", "count": 0, "verbose": false})
    );
    assert_eq!(saved["state"], "ok");
}

#[test]
fn the_effective_view_reaches_the_view_file_search_and_describe() {
    let rig = rig();
    assert_eq!(rig.view_ids(), ["fx.echo", "fx.other", "fx.third"]);
    rig.save(
        "echo",
        json!({"alias": "say", "description": "Say it for the team"}),
    )
    .unwrap();
    rig.save("third", json!({"enabled": false})).unwrap();
    for ids in [rig.view_ids(), rig.entry_ids()] {
        assert_eq!(ids, ["fx.say", "fx.other"]);
    }
    let entry = rig
        .gateway
        .entries()
        .into_iter()
        .find(|e| e.id == "fx.say")
        .unwrap();
    assert_eq!(
        (entry.name.as_str(), entry.description.as_str()),
        ("say", "Say it for the team")
    );
    assert_eq!(rig.gateway.search("say it", 5)["hits"][0]["id"], "fx.say");
    // describe: by alias and by original id; the model sees the alias and the override.
    for id in ["fx.say", "fx.echo"] {
        let described = rig.gateway.describe(id).unwrap();
        assert_eq!(
            described["structuredContent"]["tool"]["id"], "fx.say",
            "{id}"
        );
        assert_eq!(
            described["structuredContent"]["tool"]["description"],
            "Say it for the team"
        );
    }
    assert_eq!(
        kind(rig.gateway.describe("fx.third").unwrap_err()),
        "tool_disabled"
    );
    assert_eq!(
        kind(rig.gateway.describe("fx.nothing").unwrap_err()),
        "not_found"
    );
    // The operator's listing keeps everything, with original and effective values side by side.
    let listing = rig.gateway.tool_policies("fx").unwrap();
    let names: Vec<_> = listing["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["effectiveName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["say", "other", "third"]);
    assert_eq!(listing["tools"][0]["description"], "Original echo");
    assert_eq!(listing["tools"][2]["enabled"], false);
    assert_eq!(
        (
            listing["stale"].as_bool(),
            listing["discovered"].as_bool(),
            listing["relay"].as_bool()
        ),
        (Some(false), Some(true), Some(false))
    );
    // Changing a policy tells the app.
    assert!(rig
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(name, payload)| name == "muya://gateway-tool-changed"
            && payload["server"] == "fx"
            && payload["tool"] == "third"));
}

#[tokio::test]
async fn a_client_relay_lists_the_effective_tools() {
    let rig = rig_with(true);
    rig.save("echo", json!({"alias": "say", "description": "Say it"}))
        .unwrap();
    rig.save("third", json!({"enabled": false})).unwrap();
    let listed = rig.gateway.client_tools("fx", &Open).await.unwrap();
    let names: Vec<_> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["say", "other"]);
    assert_eq!(listed["tools"][0]["description"], "Say it");
    // The relay path enforces too.
    let refused = rig
        .gateway
        .run_audited("fx.third", &json!({}), &Open, true, "")
        .await;
    assert_eq!(kind(refused.result.unwrap_err()), "tool_disabled");
}

#[tokio::test]
async fn a_disabled_tool_is_refused_by_alias_and_by_original_id() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say", "enabled": false}))
        .unwrap();
    for id in ["fx.say", "fx.echo"] {
        let audited = rig
            .gateway
            .run_audited(id, &json!({}), &Open, false, "sess-A")
            .await;
        let error = audited.result.unwrap_err();
        assert_eq!(error.kind, "tool_disabled", "{id}");
        assert!(
            error.message.contains("operator disabled"),
            "{}",
            error.message
        );
        assert_eq!(
            (audited.decision, audited.canonical.as_deref()),
            ("deny", Some("echo")),
            "{id}"
        );
    }
    // Enabling it again lifts the refusal (the call then fails only because this test server does not exist).
    rig.save("echo", json!({"alias": "say"})).unwrap();
    let audited = rig
        .gateway
        .run_audited("fx.say", &json!({}), &Open, false, "")
        .await;
    assert_eq!(audited.result.unwrap_err().kind, "server_unavailable");
    assert_eq!(
        (audited.decision, audited.canonical.as_deref()),
        ("allow", Some("echo"))
    );
}

#[tokio::test]
async fn ask_parks_the_call_and_a_denial_refuses_it() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say", "ask": true, "defaults": {"text": "hi", "count": 5, "verbose": true}})).unwrap();
    // Explicit `false` and `0` win over the defaults; the absent key is filled in.
    let call = rig.spawn_run("fx.say", json!({"count": 0, "verbose": false}));
    let pending = rig.wait_pending().await;
    let effective = json!({"text": "hi", "count": 0, "verbose": false});
    assert_eq!(pending["arguments"], effective);
    assert_eq!(
        pending["hash"],
        approval::request_hash("fx", "echo", &effective)
    );
    assert_eq!(
        (
            pending["server"].as_str(),
            pending["tool"].as_str(),
            pending["alias"].as_str(),
            pending["session"].as_str()
        ),
        (Some("fx"), Some("echo"), Some("say"), Some("sess-A"))
    );
    assert!(pending["expiresAt"].as_str().is_some());
    // A decision for another request is refused and the call keeps waiting.
    let id = pending["id"].as_str().unwrap();
    assert_eq!(
        kind(
            rig.gateway
                .call_decide(id, "not-the-hash", true)
                .unwrap_err()
        ),
        "hash_mismatch"
    );
    assert_eq!(
        rig.gateway.calls_pending()["calls"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        kind(
            rig.gateway
                .call_decide("no-such-call", pending["hash"].as_str().unwrap(), true)
                .unwrap_err()
        ),
        "not_found"
    );
    rig.gateway
        .call_decide(id, pending["hash"].as_str().unwrap(), false)
        .unwrap();
    let audited = call.await.unwrap();
    assert_eq!(audited.result.unwrap_err().kind, "approval_denied");
    assert_eq!(
        (audited.decision, audited.canonical.as_deref()),
        ("deny", Some("echo"))
    );
    assert!(rig.gateway.calls_pending()["calls"]
        .as_array()
        .unwrap()
        .is_empty());
    // One answer is one answer.
    assert_eq!(
        kind(
            rig.gateway
                .call_decide(id, pending["hash"].as_str().unwrap(), true)
                .unwrap_err()
        ),
        "not_found"
    );
    let names: Vec<_> = rig
        .events
        .lock()
        .unwrap()
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    assert!(
        names.contains(&"muya://gateway-call-pending".into())
            && names.contains(&"muya://gateway-call-resolved".into())
    );
}

#[tokio::test]
async fn an_approval_lets_the_call_through_once() {
    let rig = rig();
    rig.save("other", json!({"ask": true})).unwrap();
    let call = rig.spawn_run("fx.other", json!({"q": "x"}));
    let pending = rig.wait_pending().await;
    rig.gateway
        .call_decide(
            pending["id"].as_str().unwrap(),
            pending["hash"].as_str().unwrap(),
            true,
        )
        .unwrap();
    let audited = call.await.unwrap();
    // Past the gate: the only thing left in the way is the test server that does not exist.
    assert_eq!(audited.result.unwrap_err().kind, "server_unavailable");
    assert_eq!(audited.decision, "approved");
    assert!(rig.gateway.calls_pending()["calls"]
        .as_array()
        .unwrap()
        .is_empty());
    // The next call needs its own approval.
    let again = rig.spawn_run("fx.other", json!({"q": "x"}));
    let second = rig.wait_pending().await;
    assert_ne!(second["id"], pending["id"]);
    rig.gateway
        .call_decide(
            second["id"].as_str().unwrap(),
            second["hash"].as_str().unwrap(),
            false,
        )
        .unwrap();
    assert_eq!(
        again.await.unwrap().result.unwrap_err().kind,
        "approval_denied"
    );
}

#[tokio::test]
async fn an_unanswered_call_times_out_and_leaves_nothing_waiting() {
    let rig = rig();
    rig.gateway.set_approval_wait(Duration::from_millis(150));
    rig.save("other", json!({"ask": true})).unwrap();
    let audited = rig
        .gateway
        .run_audited("fx.other", &json!({"q": "x"}), &Open, false, "")
        .await;
    assert_eq!(audited.result.unwrap_err().kind, "approval_timeout");
    assert_eq!(audited.decision, "deny");
    assert!(rig.gateway.calls_pending()["calls"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn changing_the_policy_while_the_operator_is_asked_stops_the_call() {
    let rig = rig();
    rig.save("other", json!({"ask": true})).unwrap();
    let call = rig.spawn_run("fx.other", json!({"q": "x"}));
    let pending = rig.wait_pending().await;
    rig.save("other", json!({"ask": true, "enabled": false}))
        .unwrap();
    rig.gateway
        .call_decide(
            pending["id"].as_str().unwrap(),
            pending["hash"].as_str().unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        call.await.unwrap().result.unwrap_err().kind,
        "tool_disabled"
    );
}

#[tokio::test]
async fn the_preview_hides_credentials() {
    let rig = rig();
    rig.save("echo", json!({"ask": true})).unwrap();
    let call = rig.spawn_run(
        "fx.echo",
        json!({"text": format!("{}_{}", "gh".to_owned() + "p", "a1".repeat(20)), "api_token": "hunter2"}),
    );
    let pending = rig.wait_pending().await;
    assert_eq!(
        pending["arguments"],
        json!({"text": "••••", "api_token": "••••"})
    );
    rig.gateway
        .call_decide(
            pending["id"].as_str().unwrap(),
            pending["hash"].as_str().unwrap(),
            false,
        )
        .unwrap();
    call.await.unwrap();
    assert!(
        approval::mask(&json!({"note": "plain words", "n": 3}))
            == json!({"note": "plain words", "n": 3})
    );
}

#[test]
fn a_replaced_server_does_not_inherit_the_policies() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say"})).unwrap();
    rig.save("third", json!({"enabled": false})).unwrap();
    assert_eq!(rig.entry_ids(), ["fx.say", "fx.other"]);
    // The same name now runs another program (other arguments): the stored identity no longer matches.
    seed(rig.state.path(), definition(&["two"]), false);
    let reopened = rig.reopen();
    let ids: Vec<_> = reopened.entries().into_iter().map(|e| e.id).collect();
    assert_eq!(
        ids,
        ["fx.echo", "fx.other", "fx.third"],
        "nothing of the old policies applies"
    );
    let listing = reopened.tool_policies("fx").unwrap();
    assert_eq!(listing["stale"], true);
    assert_eq!(listing["tools"][0]["alias"], Value::Null);
    // Saving binds the server's policies to what it is now, and drops the old server's settings.
    reopened
        .tool_policy_save("fx", "other", &json!({"ask": true}))
        .unwrap();
    let listing = reopened.tool_policies("fx").unwrap();
    assert_eq!(listing["stale"], false);
    assert_eq!(listing["tools"][0]["alias"], Value::Null);
    assert_eq!(listing["tools"][2]["enabled"], true);
    assert_eq!(listing["tools"][1]["ask"], true);
}

#[test]
fn putting_another_definition_makes_the_old_policies_stale_and_a_key_edit_does_not() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say"})).unwrap();
    let mut other = definition(&["changed"]);
    rig.gateway
        .put(other.clone(), Some(&other.fingerprint().unwrap()))
        .unwrap();
    assert_eq!(rig.gateway.tool_policies("fx").unwrap()["stale"], true);
    // A definition that differs only in its vault references keeps its identity.
    let same = definition(&["one"]);
    assert_eq!(
        policy::identity(&same),
        policy::identity(&definition(&["one"]))
    );
    other
        .env_refs
        .push(serde_json::from_value(json!({"name": "A_KEY", "vaultRef": "ref"})).unwrap());
    assert_eq!(
        policy::identity(&other),
        policy::identity(&definition(&["changed"]))
    );
}

#[test]
fn removing_the_server_removes_its_policies_and_a_reopen_keeps_them() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say", "ask": true}))
        .unwrap();
    let file = rig.state.path().join(policy::FILE);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let reopened = rig.reopen();
    let listing = reopened.tool_policies("fx").unwrap();
    assert_eq!(
        (
            listing["tools"][0]["alias"].as_str(),
            listing["tools"][0]["ask"].as_bool()
        ),
        (Some("say"), Some(true))
    );
    assert_eq!(reopened.entries()[0].id, "fx.say");
    reopened.remove("fx").unwrap();
    let stored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(stored["servers"], json!({}));
}

#[test]
fn reset_removes_only_the_one_tools_policy() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say"})).unwrap();
    rig.save("other", json!({"ask": true})).unwrap();
    rig.gateway.tool_policy_reset("fx", "echo").unwrap();
    let listing = rig.gateway.tool_policies("fx").unwrap();
    assert_eq!(listing["tools"][0]["alias"], Value::Null);
    assert_eq!(listing["tools"][1]["ask"], true);
    assert_eq!(rig.entry_ids(), ["fx.echo", "fx.other", "fx.third"]);
    // Resetting what has no policy is not an error.
    rig.gateway.tool_policy_reset("fx", "third").unwrap();
    assert_eq!(
        kind(rig.gateway.tool_policy_reset("nope", "x").unwrap_err()),
        "not_found"
    );
}

#[test]
fn a_policy_for_a_vanished_tool_is_kept_but_not_applied_and_an_invalid_default_is_flagged() {
    let rig = rig();
    rig.save("echo", json!({"alias": "say", "defaults": {"count": 3}}))
        .unwrap();
    rig.save("third", json!({"alias": "gone", "enabled": false}))
        .unwrap();
    // The server now offers a different set: `third` is gone and `count` became a string.
    let mut changed = tools();
    changed.remove(2);
    changed[0].input_schema["properties"]["count"] = json!({"type": "string"});
    let mut store = config::load(&rig.state.path().join(config::FILE)).unwrap();
    store.servers[0].tools = changed;
    config::save(&rig.state.path().join(config::FILE), &store).unwrap();
    let reopened = rig.reopen();
    let listing = reopened.tool_policies("fx").unwrap();
    assert_eq!(listing["orphaned"], json!(["third"]));
    assert_eq!(listing["tools"][0]["state"], "invalid");
    assert!(listing["tools"][0]["problems"][0]
        .as_str()
        .unwrap()
        .contains("count"));
    // The alias still applies; the invalid default does not.
    assert_eq!(listing["tools"][0]["effectiveName"], "say");
    let plan = {
        let state = reopened.state.lock().unwrap();
        policy::plan(&state.config.servers[0], &state.policies, "say").unwrap()
    };
    assert!(plan.defaults.is_empty());
    // The orphaned policy is still stored.
    let stored = fs::read_to_string(rig.state.path().join(policy::FILE)).unwrap();
    assert!(stored.contains("third"));
}

#[test]
fn an_unreadable_policy_file_applies_nothing_and_a_copy_is_kept() {
    let state = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    seed(state.path(), definition(&["one"]), false);
    let file = state.path().join(policy::FILE);
    fs::write(&file, "{ this is not json").unwrap();
    let (gateway, _) = open(state.path(), home.path());
    let ids: Vec<_> = gateway.entries().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["fx.echo", "fx.other", "fx.third"]);
    assert_eq!(
        fs::read_to_string(state.path().join("gateway-tool-policies.json.bad")).unwrap(),
        "{ this is not json"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{ this is not json",
        "the damaged file is not overwritten by opening"
    );
}

#[test]
fn the_audit_keeps_the_new_outcomes_and_never_a_value() {
    let record = crate::gateway::sanitize(
        &json!({"id": "fx.say", "via": "test", "outcome": "approval_denied", "decision": "deny", "canonicalTool": "echo",
                "client": "unknown", "argsSummary": {"text": {"type": "string", "len": 3}}}),
        "muya-app",
        "2026-01-01T00:00:00Z",
    );
    assert_eq!(
        (
            record["via"].as_str(),
            record["outcome"].as_str(),
            record["decision"].as_str(),
            record["canonicalTool"].as_str()
        ),
        (
            Some("test"),
            Some("approval_denied"),
            Some("deny"),
            Some("echo")
        )
    );
    for outcome in ["tool_disabled", "approval_timeout"] {
        assert_eq!(
            crate::gateway::sanitize(&json!({"id": "fx.say", "outcome": outcome}), "", "t")
                ["outcome"],
            outcome
        );
    }
    let odd = crate::gateway::sanitize(&json!({"id": "fx.say", "decision": "root"}), "", "t");
    assert_eq!(odd["decision"], "allow");
    assert!(odd.get("canonicalTool").is_none());
}

#[test]
fn inner_rules_persist_by_lowercase_id_and_follow_the_server_identity() {
    let rig = rig();
    let gateway = &rig.gateway;
    gateway.inner_policy_save("fx", "Tracker.Get_Issue", &json!("on")).unwrap();
    rig.save("echo", json!({"ask":true})).unwrap();
    let reopened = rig.reopen();
    assert_eq!(reopened.tool_policies("fx").unwrap()["inner"], json!([{"id":"tracker.get_issue","mode":"on"}]));
    reopened.tool_policy_reset("fx", "echo").unwrap();
    assert_eq!(reopened.tool_policies("fx").unwrap()["inner"].as_array().unwrap().len(), 1);
    let changed = definition(&["another"]);
    reopened.put(changed.clone(), Some(&changed.fingerprint().unwrap())).unwrap();
    let listing = reopened.tool_policies("fx").unwrap();
    assert_eq!(listing["stale"], true);
    assert_eq!(listing["inner"], json!([]));
    reopened.inner_policy_save("fx", "wiki.get_page", &json!("off")).unwrap();
    assert_eq!(reopened.tool_policies("fx").unwrap()["inner"], json!([{"id":"wiki.get_page","mode":"off"}]));
    reopened.inner_policy_save("fx", "Wiki.Get_Page", &Value::Null).unwrap();
    let saved = policy::load(&rig.state.path().join(policy::FILE));
    assert!(saved.servers.is_empty() && saved.inner.is_empty());
}
