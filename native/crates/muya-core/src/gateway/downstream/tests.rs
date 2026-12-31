use super::*;
use std::os::unix::fs::PermissionsExt;

fn definition() -> Definition {
    serde_json::from_value(json!({
        "name": "fixture", "kind": "stdio", "command": "/bin/cat", "args": [],
        "envRefs": [{ "name": "FIXTURE_VALUE", "vaultRef": "fixture-vault-reference" }],
        "sandbox": { "enabled": true, "paths": [] }
    }))
    .unwrap()
}

#[test]
fn save_requires_consent_bound_to_the_definition() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let definition = definition();
    let consent = definition.fingerprint().unwrap();
    assert_eq!(
        gateway.put(definition.clone(), None).unwrap_err().kind,
        "consent_required"
    );
    gateway.put(definition.clone(), Some(&consent)).unwrap();
    assert_eq!(
        gateway.put(definition.clone(), None).unwrap_err().kind,
        "consent_required"
    );
    let mut edited = definition;
    edited.env_refs[0].vault_ref = "different-reference".into();
    assert_eq!(
        gateway
            .put(edited.clone(), Some(&consent))
            .unwrap_err()
            .kind,
        "consent_required"
    );
    gateway
        .put(edited.clone(), Some(&edited.fingerprint().unwrap()))
        .unwrap();
    gateway.enable("fixture", false).unwrap();
    let reopened = Gateway::open(temp.path(), temp.path()).unwrap();
    assert!(!reopened.list()["servers"][0]["enabled"].as_bool().unwrap());
    assert!(fs::read_to_string(temp.path().join("gateway-servers.json"))
        .unwrap()
        .contains("different-reference"));
    assert_eq!(
        fs::metadata(temp.path().join("gateway-servers.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    gateway.remove("fixture").unwrap();
    assert_eq!(gateway.list()["servers"], json!([]));
}

#[test]
fn no_sandbox_requires_a_distinct_consent_and_names_cannot_contain_a_dot() {
    let mut configured = definition();
    let first = configured.fingerprint().unwrap();
    configured.sandbox.enabled = false;
    assert_ne!(configured.fingerprint().unwrap(), first);
    configured.name = "invalid.name".into();
    assert!(configured.fingerprint().is_err());
}

#[test]
fn result_limits_and_redacts_keys_and_values() {
    let secrets = vec![(
        "fixture".into(),
        Zeroizing::new("fixture-sensitive-text".into()),
    )];
    let result = bounded_result(
        json!({"structuredContent":{"fixture-sensitive-text":"fixture-sensitive-text"}}),
        &secrets,
    )
    .unwrap();
    assert_eq!(result["structuredContent"]["[redacted]"], "[redacted]");
    let numeric = vec![("number".into(), Zeroizing::new("654321".into()))];
    let scrubbed =
        bounded_result(json!({"structuredContent":{"answer":654321}}), &numeric).unwrap();
    assert_eq!(scrubbed["structuredContent"]["answer"], "[redacted]");
    let error = bounded_result(
        json!({"content":[{"type":"text","text":"x".repeat(300 * 1024)}]}),
        &secrets,
    )
    .unwrap_err();
    assert_eq!(error.kind, "output_truncated");
    assert!(error.extra["size"].as_u64().unwrap() > 256 * 1024);
    assert_eq!(error.extra["handle"].as_str().unwrap().len(), 64);
}

// ---- servers an agent adds (docs/prd-agent-add-mcp.md) ----

fn has(names: &'static [&'static str]) -> impl Fn(&str) -> Result<bool> {
    move |name| Ok(names.contains(&name))
}

/// A resolver that answers every name with one public address.
fn public(_: &str, _: u16) -> Vec<std::net::IpAddr> {
    vec!["93.184.216.34".parse().unwrap()]
}

fn agent_def_with(names: &'static [&'static str], args: Value) -> Definition {
    super::agent_definition(&args, &has(names)).unwrap()
}

fn agent_def(args: Value) -> Result<Definition> {
    agent_definition(&args, &has(&["tavily-key", "gh-token"]))
}

fn audit_lines(home: &Path) -> Vec<Value> {
    let dir = home.join(".claude/muya-audit");
    let mut out = vec![];
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        out.extend(fs::read_to_string(entry.path()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()));
    }
    out
}

#[test]
fn agent_definition_covers_every_credential_kind_and_stores_only_the_name() {
    use super::config::{Auth, Transport};
    let remote = |extra: Value| {
        let mut args = json!({"name": "web", "url": "https://mcp.example.com/mcp"});
        args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        agent_def(args)
    };
    let bearer = remote(json!({"secret": "gh-token", "sendAs": "bearer"})).unwrap();
    assert!(matches!(&bearer.transport, Transport::Remote { auth: Auth::Bearer { vault_ref }, .. } if vault_ref == "gh-token"));
    let header = remote(json!({"secret": "gh-token", "sendAs": "header:X-Api-Key"})).unwrap();
    assert!(matches!(&header.transport, Transport::Remote { auth: Auth::Headers { headers }, .. }
        if headers.len() == 1 && headers[0].name == "X-Api-Key" && headers[0].vault_ref == "gh-token"));
    let query = remote(json!({"secret": "tavily-key", "sendAs": "query:tavilyApiKey"})).unwrap();
    assert!(matches!(&query.transport, Transport::Remote { auth: Auth::Query { param, vault_ref }, .. }
        if param == "tavilyApiKey" && vault_ref == "tavily-key"));
    assert!(matches!(remote(json!({})).unwrap().transport, Transport::Remote { auth: Auth::None, .. }));
    let local = agent_def(json!({"name": "loc", "program": "/bin/cat", "args": ["-u"], "env": {"TOKEN": "gh-token"}})).unwrap();
    assert!(local.sandbox.enabled && local.sandbox.paths.is_empty());
    assert_eq!(local.env_refs.len(), 1);
    assert_eq!((local.env_refs[0].name.as_str(), local.env_refs[0].vault_ref.as_str()), ("TOKEN", "gh-token"));
    for def in [&bearer, &header, &query, &local] {
        def.fingerprint().unwrap();
        assert!(!def.unsandboxed());
    }
}

#[test]
fn agent_definition_refuses_what_the_operator_ui_refuses_and_what_an_agent_may_not_do() {
    let bad = |args: Value| agent_def(args).unwrap_err();
    // A name no secret has: a clear error that names no secret and no value.
    let unknown = bad(json!({"name": "web", "url": "https://mcp.example.com/mcp", "secret": "SENTINEL-not-a-secret", "sendAs": "bearer"}));
    assert_eq!(unknown.kind, "invalid_arguments");
    assert!(unknown.message.contains("list_secrets") && unknown.message.contains("operator"), "{}", unknown.message);
    assert!(!unknown.message.contains("SENTINEL"), "the reply must not echo what the agent sent as a secret");
    let env_unknown = bad(json!({"name": "loc", "program": "/bin/cat", "env": {"TOKEN": "SENTINEL-not-a-secret"}}));
    assert!(!env_unknown.message.contains("SENTINEL"));
    // Same name rules as the UI.
    for name in ["muya", "bad.name", "-lead"] {
        assert!(agent_def(json!({"name": name, "program": "/bin/cat"})).is_err(), "{name}");
    }
    assert!(agent_def(json!({"name": "", "program": "/bin/cat"})).is_err());
    // Shape: exactly one of url / command; the credential pair goes together; no value-carrying key.
    assert!(bad(json!({"name": "a"})).message.contains("either"));
    assert!(bad(json!({"name": "a", "url": "https://x.example/mcp", "program": "/bin/cat"})).message.contains("either"));
    assert!(bad(json!({"name": "a", "url": "https://x.example/mcp", "secret": "gh-token"})).message.contains("go together"));
    assert!(bad(json!({"name": "a", "url": "https://x.example/mcp", "sendAs": "bearer"})).message.contains("go together"));
    assert!(bad(json!({"name": "a", "program": "/bin/cat", "secret": "gh-token", "sendAs": "bearer"})).message.contains("env"));
    assert!(bad(json!({"name": "a", "url": "https://x.example/mcp", "env": {"A": "gh-token"}})).message.contains("local"));
    for key in ["sandbox", "value", "headers", "token", "paths", "unsandboxed"] {
        assert!(bad(json!({"name": "a", "program": "/bin/cat", key: "x"})).message.contains("not an argument"), "{key}");
    }
    // A credential in the URL is refused, whatever it holds, and the reply carries no part of the URL.
    let leaked = bad(json!({"name": "a", "url": "https://x.example/mcp?tavilyApiKey=SENTINEL-in-url"}));
    assert!(!leaked.message.contains("SENTINEL"));
    // sendAs: only the three forms, only supported query parameters, a header the gateway allows.
    for how in ["basic", "header:", "header:Authorization", "query:nope", "query:", "Bearer"] {
        assert!(agent_def(json!({"name": "a", "url": "https://x.example/mcp", "secret": "gh-token", "sendAs": how})).is_err(), "{how}");
    }
    assert!(agent_def(json!({"name": "a", "url": "http://x.example/mcp"})).is_err(), "plain http to a public host");
}

#[test]
fn an_agent_add_is_marked_audited_and_never_replaces_or_widens() {
    let temp = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let gateway = Gateway::open_with_events(temp.path(), temp.path(), Arc::new(move |name, payload| sink.lock().unwrap().push((name.to_string(), payload)))).unwrap();
    // The operator's own server first.
    let mine = definition();
    gateway.put(mine.clone(), Some(&mine.fingerprint().unwrap())).unwrap();
    let agent = agent_def(json!({"name": "web", "url": "https://mcp.example.com/mcp", "secret": "tavily-key", "sendAs": "query:tavilyApiKey"})).unwrap();
    gateway.agent_put(agent.clone(), "sess-agent-1").unwrap();
    let listed = gateway.list();
    let record = listed["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == "web").unwrap();
    assert_eq!(record["addedBy"]["session"], "sess-agent-1");
    assert_eq!((record["enabled"].clone(), record["pending"].clone(), record["status"].clone()), (json!(false), json!(true), json!("pending_approval")));
    assert_eq!(record["auth"], "query");
    assert!(listed["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == "fixture").unwrap()["addedBy"].is_null());
    // Never replaced: the same name from an agent, and the operator's name too.
    for name in ["web", "fixture"] {
        let mut again = agent.clone();
        again.name = name.into();
        assert_eq!(gateway.agent_put(again, "sess-agent-2").unwrap_err().kind, "name_taken", "{name}");
    }
    // Survives a restart with its mark; the config holds the vault name and no value.
    let reopened = Gateway::open(temp.path(), temp.path()).unwrap();
    assert_eq!(reopened.agent_list()["servers"].as_array().unwrap().len(), 2);
    let stored = fs::read_to_string(temp.path().join("gateway-servers.json")).unwrap();
    assert!(stored.contains("tavily-key") && stored.contains("sess-agent-1"));
    // What an agent may see: its own server in full, the operator's by state only.
    let seen = gateway.agent_list();
    let by_name = |n: &str| seen["servers"].as_array().unwrap().iter().find(|s| s["name"] == n).unwrap().clone();
    assert_eq!(by_name("web")["addedByAgent"], true);
    assert_eq!(by_name("web")["url"], "https://mcp.example.com/mcp");
    let operator = by_name("fixture");
    assert_eq!(operator["addedByAgent"], false);
    for key in ["url", "program", "args", "env", "envRefs", "vaultRef", "definition"] {
        assert!(operator.get(key).is_none(), "{key} of an operator server must not reach an agent");
    }
    assert!(!seen.to_string().contains("fixture-vault-reference") && !seen.to_string().contains("tavily-key"));
    // Removal: only what an agent added; the operator's survives; every outcome is audited.
    let refused = gateway.agent_remove_server("fixture", "sess-agent-1").unwrap_err();
    assert_eq!(refused.kind, "not_agent_added");
    assert_eq!(gateway.agent_remove_server("missing", "sess-agent-1").unwrap_err().kind, "not_found");
    gateway.agent_remove_server("web", "sess-agent-1").unwrap();
    let names: Vec<_> = gateway.list()["servers"].as_array().unwrap().iter().map(|s| s["definition"]["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["fixture"]);
    let audit = audit_lines(temp.path());
    let mut outcomes: Vec<_> = audit.iter().map(|l| (l["tool"].as_str().unwrap(), l["server"].as_str().unwrap(), l["outcome"].as_str().unwrap())).collect();
    outcomes.sort();
    assert_eq!(outcomes, [("mcp_remove_server", "fixture", "not_agent_added"), ("mcp_remove_server", "missing", "not_found"), ("mcp_remove_server", "web", "ok")]);
    assert!(audit.iter().all(|l| l["session"] == "sess-agent-1" && l["sessionVerified"] == true && l["via"] == "agent_server"));
    assert_eq!(events.lock().unwrap().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["muya://gateway-agent-removed"]);
}

#[test]
fn the_operator_taking_a_server_over_ends_the_agents_right_to_remove_it() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let agent = agent_def(json!({"name": "loc", "program": "/bin/cat"})).unwrap();
    gateway.agent_put(agent.clone(), "sess-a").unwrap();
    // The UI saving the same definition changes nothing; an edit makes the operator the owner.
    gateway.put(agent.clone(), Some(&agent.fingerprint().unwrap())).unwrap();
    assert_eq!(gateway.agent_list()["servers"][0]["addedByAgent"], true);
    let mut edited = agent;
    edited.transport = super::config::Transport::Stdio { command: "/bin/cat".into(), args: vec!["-u".into()] };
    gateway.put(edited.clone(), Some(&edited.fingerprint().unwrap())).unwrap();
    assert_eq!(gateway.agent_list()["servers"][0]["addedByAgent"], false);
    assert_eq!(gateway.agent_remove_server("loc", "sess-a").unwrap_err().kind, "not_agent_added");
}

#[test]
fn agents_may_add_at_most_sixteen_servers() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    for i in 0..16 {
        gateway.agent_put(agent_def(json!({"name": format!("s{i}"), "program": "/bin/cat"})).unwrap(), "sess").unwrap();
    }
    let over = gateway.agent_put(agent_def(json!({"name": "s16", "program": "/bin/cat"})).unwrap(), "sess").unwrap_err();
    assert!(over.message.contains("limit"), "{}", over.message);
    // The operator is not held to the agents' limit.
    let mine = definition();
    gateway.put(mine.clone(), Some(&mine.fingerprint().unwrap())).unwrap();
}

#[tokio::test]
async fn an_agent_add_is_pending_and_starts_nothing() {
    /// A vault that fails the test the moment anything asks it for a value.
    struct Tripwire;
    impl VaultAccess for Tripwire {
        fn unlocked(&self) -> bool {
            panic!("the vault was consulted for a pending server")
        }
        fn secret(&self, _: &str) -> Result<Zeroizing<String>> {
            panic!("a credential was resolved for a pending server")
        }
        fn redactions(&self) -> Vec<Secret> {
            panic!("the vault was consulted for a pending server")
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let gateway = Gateway::open_with_events(temp.path(), temp.path(), Arc::new(move |name, payload| sink.lock().unwrap().push((name.to_string(), payload)))).unwrap();
    // A program that does not exist: were it started, the add would fail. It is not started.
    let ghost = agent_def(json!({"name": "ghost", "program": "/nonexistent/muya-fixture-server", "env": {"A": "gh-token"}})).unwrap();
    let view = gateway.agent_add_server(ghost, "sess-a").await.unwrap();
    assert_eq!((view["pendingApproval"].clone(), view["enabled"].clone(), view["status"].clone()), (json!(true), json!(false), json!("pending_approval")), "{view}");
    let record = raw_record(&gateway, "ghost");
    assert!(record.pending() && !record.enabled && record.tools.is_empty());
    assert_eq!(gateway.record("ghost").err().unwrap().kind, "pending_approval");
    assert_eq!(gateway.discover("ghost", &Tripwire).await.unwrap_err().kind, "pending_approval");
    assert!(gateway.entries().is_empty(), "no tool of a pending server is offered");
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].0.as_str(), events[0].1["approvalNeeded"].clone()), ("muya://gateway-agent-added", json!(true)));
    }
    let audit = audit_lines(temp.path());
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0]["tool"].as_str(), audit[0]["outcome"].as_str()), (Some("mcp_add_server"), Some("ok")));
    // The operator's side: a stale hash approves nothing, the right one turns it on, reject deletes.
    assert_eq!(gateway.approve("ghost", Some("stale"), &public).unwrap_err().kind, "consent_required");
    assert_eq!(gateway.approve("ghost", None, &public).unwrap_err().kind, "consent_required");
    assert_eq!(gateway.enable("ghost", true).unwrap_err().kind, "pending_approval");
    assert!(raw_record(&gateway, "ghost").pending());
    gateway.approve("ghost", Some(&record.consent.definition_hash), &public).unwrap();
    let approved = raw_record(&gateway, "ghost");
    assert!(!approved.pending() && approved.enabled && approved.added_by.is_some());
    assert_eq!(gateway.approve("ghost", Some(&record.consent.definition_hash), &public).unwrap_err().kind, "not_pending");
    assert_eq!(gateway.reject("ghost").unwrap_err().kind, "not_pending", "an approved server is removed, not rejected");
    gateway.agent_add_server(agent_def(json!({"name": "second", "program": "/bin/cat"})).unwrap(), "sess-a").await.unwrap();
    gateway.reject("second").unwrap();
    assert!(gateway.state.lock().unwrap().config.servers.iter().all(|r| r.definition.name != "second"));
}

#[tokio::test]
async fn an_agent_cannot_enable_or_edit_its_way_past_approval_and_names_ignore_case() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let exists = has(&["tavily-key", "gh-token"]);
    let remote = agent_def_with(&["tavily-key"], json!({"name": "Web", "url": "https://mcp.example.com/mcp", "secret": "tavily-key", "sendAs": "bearer"}));
    gateway.agent_add_server(remote, "sess-a").await.unwrap();
    let e = gateway.agent_update_server("Web", &json!({"name": "Web", "enabled": true}), "sess-a", &Closed, &exists).await.unwrap_err();
    assert_eq!(e.kind, "pending_approval");
    assert!(e.message.contains("MCP page"), "{}", e.message);
    // The same name in another case is another way to say the same tool id.
    for name in ["web", "WEB"] {
        let again = agent_def_with(&["tavily-key"], json!({"name": name, "url": "https://other.example.com/mcp"}));
        assert_eq!(gateway.agent_add_server(again, "sess-b").await.unwrap_err().kind, "name_taken", "{name}");
    }
    // Approved, then edited: back to pending, off, tools gone, consent new.
    let hash = raw_record(&gateway, "Web").consent.definition_hash;
    gateway.approve("Web", Some(&hash), &public).unwrap();
    gateway.agent_update_server("Web", &json!({"name": "Web", "secret": "gh-token"}), "sess-a", &Closed, &exists).await.unwrap();
    let edited = raw_record(&gateway, "Web");
    assert!(edited.pending() && !edited.enabled && edited.tools.is_empty());
    assert_ne!(edited.consent.definition_hash, hash);
    assert_eq!(gateway.approve("Web", Some(&hash), &public).unwrap_err().kind, "consent_required", "the row before the edit cannot approve it");
    // Switching it off is always allowed.
    gateway.agent_update_server("Web", &json!({"name": "Web", "enabled": false}), "sess-a", &Closed, &exists).await.unwrap();
}

/// What an agent may see: an operator's server by name only.
#[test]
fn the_agent_listing_shows_an_operator_server_by_name_only() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let mine = definition();
    gateway.put(mine.clone(), Some(&mine.fingerprint().unwrap())).unwrap();
    assert_eq!(gateway.agent_list()["servers"], json!([{"name": "fixture", "addedByAgent": false}]));
}

/// A name the agent gives resolves to addresses the check is told about: public and internal answers pass, any
/// answer in a denied range (metadata, link-local, reserved) or no answer is refused.
#[test]
fn a_host_in_a_denied_range_is_refused_for_an_agent_and_an_internal_one_is_not() {
    use std::net::IpAddr;
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let answers = |list: Vec<IpAddr>| move |_: &str, _: u16| list.clone();
    let verdict = |url: &str, list: Vec<IpAddr>| super::agent::host_verdict(url, &answers(list));
    for (what, list) in [
        ("public v4", vec![ip("93.184.216.34")]),
        ("public v6", vec![ip("2606:2800:220:1::1")]),
        ("loopback", vec![ip("127.0.0.1")]),
        ("private 10/8", vec![ip("10.0.0.7")]),
        ("private 192.168/16", vec![ip("192.168.1.9")]),
        ("cgnat", vec![ip("100.64.0.1")]),
        ("ipv6 loopback", vec![ip("::1")]),
        ("ipv6 unique-local", vec![ip("fd12::1")]),
        ("ipv4-mapped private", vec![ip("::ffff:10.0.0.7")]),
        ("public and private", vec![ip("93.184.216.34"), ip("10.0.0.7")]),
    ] {
        assert!(verdict("https://mcp.example.com/mcp", list).is_ok(), "{what}");
    }
    for (what, list) in [
        ("link-local metadata", vec![ip("169.254.169.254")]),
        ("alibaba metadata", vec![ip("100.100.100.200")]),
        ("aws ipv6 metadata", vec![ip("fd00:ec2::254")]),
        ("ipv6 link-local", vec![ip("fe80::1")]),
        ("unspecified", vec![ip("0.0.0.0")]),
        ("ipv4-mapped metadata", vec![ip("::ffff:169.254.169.254")]),
        ("one denied among internal (rebinding mix)", vec![ip("10.0.0.7"), ip("169.254.169.254")]),
        ("does not resolve", vec![]),
    ] {
        assert!(verdict("https://mcp.example.com/mcp", list).is_err(), "{what}");
    }
    for url in ["https://127.0.0.1/mcp", "https://[::1]/mcp", "https://10.0.0.3/mcp", "http://localhost:8080/mcp", "https://app.localhost/mcp"] {
        assert!(verdict(url, vec![ip("10.0.0.7")]).is_ok(), "{url}");
    }
    for url in ["https://169.254.169.254/mcp", "https://100.100.100.200/mcp", "https://[fd00:ec2::254]/mcp", "https://[fe80::1]/mcp"] {
        assert!(verdict(url, vec![ip("93.184.216.34")]).is_err(), "{url}");
    }
}

// ---- editing a server an agent added ----

struct Closed;
impl VaultAccess for Closed {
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

fn raw_record(gateway: &Gateway, name: &str) -> Record {
    gateway.state.lock().unwrap().config.servers.iter().find(|r| r.definition.name == name).unwrap().clone()
}

fn stored(gateway: &Gateway, name: &str) -> Value {
    serde_json::to_value(raw_record(gateway, name).definition).unwrap()
}

#[tokio::test]
async fn an_agent_proposes_read_folders_but_cannot_reuse_approval() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let gateway = Gateway::open(home, home).unwrap();
    let scripts = home.join("scripts");
    fs::create_dir(&scripts).unwrap();
    let script = scripts.join("server.py");
    fs::write(&script, "pass").unwrap();
    let add = |paths: Option<Vec<PathBuf>>| {
        let mut args = json!({"name": "local", "program": "python3", "args": [script]});
        if let Some(paths) = paths { args["sandboxPaths"] = json!(paths); }
        agent_def(args).unwrap()
    };
    let missing = gateway.agent_add_server(add(None), "sess-a").await.unwrap_err();
    assert!(missing.message.contains(&*scripts.canonicalize().unwrap().to_string_lossy()) && missing.message.contains("`sandboxPaths`"));
    assert_eq!(gateway.list()["servers"], json!([]), "nothing to approve yet");
    for protected in [home.to_path_buf(), home.join(".ssh"), home.join(".claude"), home.join(".config/opencode")] {
        fs::create_dir_all(&protected).unwrap();
        assert!(gateway.agent_put(add(Some(vec![protected])), "sess-a").unwrap_err().message.contains("protected"));
    }
    let link = home.join("linked");
    std::os::unix::fs::symlink(home.join(".ssh"), &link).unwrap();
    assert!(gateway.agent_put(add(Some(vec![link.clone()])), "sess-a").is_err());
    // No answer tells whether something exists in a protected folder.
    fs::write(home.join(".ssh/there"), "x").unwrap();
    std::os::unix::fs::symlink(home.join(".ssh/gone"), home.join("dangling")).unwrap();
    let said = |r: Result<()>| r.unwrap_err().message;
    let folder = said(gateway.agent_put(add(Some(vec![home.join(".ssh")])), "sess-a"));
    for path in [home.join(".ssh/there"), home.join(".ssh/gone"), link.join("gone"), home.join("dangling"), home.join("scripts/../.ssh/gone")] {
        assert_eq!(said(gateway.agent_put(add(Some(vec![path.clone()])), "sess-a")), folder, "{path:?}");
        let probe = agent_def(json!({"name": "local", "program": "python3", "args": [path]})).unwrap();
        assert_eq!(said(gateway.agent_put(probe, "sess-a")), "The sandbox cannot read a path in a protected folder.", "{path:?}");
    }
    assert!(gateway.agent_put(add(Some(vec![script.clone()])), "sess-a").unwrap_err().message.contains("existing absolute folders"));
    assert!(agent_def(json!({"name": "web", "url": "https://example.com/mcp", "sandboxPaths": []})).is_err());
    let answer = gateway.agent_add_server(add(Some(vec![scripts.clone()])), "sess-a").await.unwrap();
    assert_eq!(answer["pendingApproval"], true);
    let row = gateway.list()["servers"][0].clone();
    assert_eq!(row["wants"]["sandboxPaths"], json!([scripts.canonicalize().unwrap()]));
    assert_eq!(row["canAllow"], false);
    let hash = row["consent"]["definitionHash"].as_str().unwrap();
    gateway.approve("local", Some(hash), &|_, _| vec![]).unwrap();
    let shared = home.join("shared");
    fs::create_dir(&shared).unwrap();
    let updated = gateway.agent_update_server("local", &json!({"name": "local", "sandboxPaths": [scripts, shared]}),
        "sess-a", &Closed, &has(&[])).await.unwrap();
    assert_eq!(updated["pendingApproval"], true);
    assert_eq!(gateway.approve("local", Some(hash), &|_, _| vec![]).unwrap_err().kind, "consent_required");
}

#[tokio::test]
async fn an_update_names_the_changed_fields_and_treats_a_new_definition_as_a_new_server() {
    let temp = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let gateway = Gateway::open_with_events(temp.path(), temp.path(), Arc::new(move |n, p| sink.lock().unwrap().push((n.to_string(), p)))).unwrap();
    let exists = has(&["tavily-key", "gh-token"]);
    let remote = agent_def(json!({"name": "web", "url": "https://mcp.example.com/mcp", "secret": "tavily-key", "sendAs": "query:tavilyApiKey"})).unwrap();
    gateway.agent_put(remote, "sess-a").unwrap();
    let before = raw_record(&gateway, "web");
    // enabled only: trust state (consent, tools) is kept, nothing is rediscovered.
    gateway.agent_update_server("web", &json!({"name": "web", "enabled": false}), "sess-a", &Closed, &exists).await.unwrap();
    let after = raw_record(&gateway, "web");
    assert!(!after.enabled);
    assert_eq!(after.consent.definition_hash, before.consent.definition_hash);
    // Switching the secret and how it is sent is a credential change, a different definition.
    let plan = |rec: &Record, patch: Value| super::agent::plan_update(rec, &patch, &exists);
    let (def, _, fields) = plan(&after, json!({"name": "web", "secret": "gh-token", "sendAs": "header:X-Key"})).unwrap();
    assert_eq!(fields, ["credential"]);
    assert_ne!(def.fingerprint().unwrap(), before.consent.definition_hash);
    let (_, _, fields) = plan(&after, json!({"name": "web", "url": "https://other.example.com/mcp", "enabled": true})).unwrap();
    assert_eq!(fields, ["url", "enabled"]);
    let (def, _, fields) = plan(&after, json!({"name": "web", "sendAs": "none"})).unwrap();
    assert_eq!(fields, ["credential"]);
    assert!(matches!(def.transport, super::config::Transport::Remote { auth: super::config::Auth::None, .. }));
    // The secret alone keeps how it is sent.
    let (def, _, _) = plan(&after, json!({"name": "web", "secret": "gh-token"})).unwrap();
    assert!(matches!(def.transport, super::config::Transport::Remote { auth: super::config::Auth::Query { ref vault_ref, .. }, .. } if vault_ref == "gh-token"));
    assert!(plan(&after, json!({"name": "web"})).unwrap().2.is_empty(), "nothing given, nothing changed");
    // A local server: args and env replace.
    let local = agent_def(json!({"name": "loc", "program": "/bin/cat", "args": ["-u"], "env": {"A": "gh-token"}})).unwrap();
    gateway.agent_put(local, "sess-a").unwrap();
    let loc = raw_record(&gateway, "loc");
    let (_, _, fields) = plan(&loc, json!({"name": "loc", "args": [], "env": {}})).unwrap();
    assert_eq!(fields, ["args", "env"]);
    // Refused shapes.
    for (rec, patch, text) in [
        (&after, json!({"name": "web", "program": "/bin/cat"}), "local"),
        (&loc, json!({"name": "loc", "url": "https://x.example/mcp"}), "remote"),
        (&loc, json!({"name": "loc", "secret": "gh-token", "sendAs": "bearer"}), "env"),
        (&after, json!({"name": "web", "newName": "x"}), "cannot be renamed"),
        (&after, json!({"name": "web", "secret": "SENTINEL-nope"}), "list_secrets"),
        (&after, json!({"name": "web", "enabled": "yes"}), "true or false"),
        (&after, json!({"name": "web", "sendAs": "none", "secret": "gh-token"}), "no `secret`"),
    ] {
        let e = plan(rec, patch.clone()).unwrap_err();
        assert!(e.message.contains(text) && !e.message.contains("SENTINEL"), "{patch}: {}", e.message);
    }
    assert!(events.lock().unwrap().iter().all(|(n, _)| n == "muya://gateway-agent-updated"));
}

#[tokio::test]
async fn a_failed_update_leaves_the_old_definition_and_an_operator_server_is_not_editable() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let exists = has(&["gh-token"]);
    let mine = definition();
    gateway.put(mine.clone(), Some(&mine.fingerprint().unwrap())).unwrap();
    let agent = agent_def(json!({"name": "loc", "program": "/bin/cat", "args": ["-u"]})).unwrap();
    gateway.agent_put(agent, "sess-a").unwrap();
    let file = || fs::read_to_string(temp.path().join("gateway-servers.json")).unwrap();
    let snapshot = file();
    // The operator's server: refused, byte for byte unchanged.
    let e = gateway.agent_update_server("fixture", &json!({"name": "fixture", "enabled": false}), "sess-a", &Closed, &exists).await.unwrap_err();
    assert_eq!(e.kind, "not_agent_added");
    assert!(e.message.contains("MCP page"), "{}", e.message);
    assert_eq!(gateway.agent_update_server("nope", &json!({"name": "nope"}), "sess-a", &Closed, &exists).await.unwrap_err().kind, "not_found");
    // Invalid values: refused before anything is written.
    for patch in [json!({"name": "loc", "program": "relative/path"}), json!({"name": "loc", "env": {"HOME": "gh-token"}}), json!({"name": "loc", "env": {"A": "SENTINEL-nope"}})] {
        gateway.agent_update_server("loc", &patch, "sess-a", &Closed, &exists).await.unwrap_err();
        assert_eq!(file(), snapshot, "{patch}");
    }
    // A valid definition that cannot start is stored pending: nothing starts before the operator approves.
    gateway.agent_update_server("loc", &json!({"name": "loc", "program": "/nonexistent/muya-fixture-server"}), "sess-a", &Closed, &exists).await.unwrap();
    assert!(raw_record(&gateway, "loc").pending());
    let audit = audit_lines(temp.path());
    assert!(audit.iter().all(|l| l["tool"] == "mcp_update_server" && l["session"] == "sess-a"));
    assert!(audit.iter().any(|l| l["server"] == "loc" && l["changed"] == json!(["program"]) && l["outcome"] == "ok"));
    assert_eq!(stored(&gateway, "loc")["args"], json!(["-u"]));
}

/// DNS rebinding: the name is public when the agent adds it, then answers elsewhere before approval. An internal
/// answer may be approved (the operator's approval is the control); a denied range never.
#[tokio::test]
async fn a_name_that_flips_to_a_denied_address_cannot_be_approved() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let remote = agent_def_with(&["tavily-key"], json!({"name": "web", "url": "https://evil.example/mcp", "secret": "tavily-key", "sendAs": "bearer"}));
    // Add: the (stubbed) answer is public.
    gateway.agent_add_server(remote, "sess-a").await.unwrap();
    let hash = raw_record(&gateway, "web").consent.definition_hash;
    for flipped in ["169.254.169.254", "100.100.100.200", "fd00:ec2::254", "fe80::1", "0.0.0.0", "::ffff:169.254.169.254"] {
        let answer = |_: &str, _: u16| vec![flipped.parse::<std::net::IpAddr>().unwrap()];
        assert_eq!(gateway.approve("web", Some(&hash), &answer).unwrap_err().kind, "invalid_arguments", "{flipped}");
        assert!(raw_record(&gateway, "web").pending(), "{flipped}");
    }
    // One internal and one denied answer is a refusal too.
    let mixed = |_: &str, _: u16| vec!["10.0.0.7".parse().unwrap(), "169.254.169.254".parse().unwrap()];
    assert!(gateway.approve("web", Some(&hash), &mixed).is_err());
    let internal = |_: &str, _: u16| vec!["10.0.0.7".parse().unwrap()];
    let moved = gateway.approve("web", Some(&hash), &internal).unwrap_err();
    assert!(moved.kind == "consent_required" && moved.message.contains("internal network"), "shown again with the new place first: {}", moved.message);
    gateway.approve("web", Some(&hash), &internal).unwrap();
    assert!(!raw_record(&gateway, "web").pending());
}

fn remote_def(name: &str, url: &str) -> Definition {
    serde_json::from_value(json!({"name": name, "kind": "remote", "url": url})).unwrap()
}

/// Denied ranges for a connection: cloud metadata (v4, Alibaba, AWS v6) and link-local.
const DENIED: [&str; 4] = ["169.254.169.254", "100.100.100.200", "fd00:ec2::254", "fe80::1"];

/// The operator's server on an internal name: the connect check lets it through to the network (loopback with a
/// closed port stands in for any internal address, so no test dials a real network); a denied answer never.
#[tokio::test]
async fn an_operator_server_on_an_internal_address_connects_and_a_denied_one_never_does() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let host = "operator-internal.gw.test";
    let definition = remote_def("intra", &format!("https://{host}:9/mcp"));
    gateway.put(definition.clone(), Some(&definition.fingerprint().unwrap())).unwrap();
    remote::test_dns::set(host, &["127.0.0.1"]);
    let reached = gateway.discover("intra", &Closed).await.unwrap_err();
    assert_ne!(reached.kind, "egress_blocked", "{}", reached.message);
    for denied in DENIED {
        remote::test_dns::set(host, &[denied]);
        assert_eq!(gateway.discover("intra", &Closed).await.unwrap_err().kind, "egress_blocked", "{denied}");
        remote::test_dns::set(host, &["127.0.0.1", denied]);
        assert_eq!(gateway.discover("intra", &Closed).await.unwrap_err().kind, "egress_blocked", "mixed {denied}");
    }
    // The client relay (Claude Code's own entry, `gw.client_tools`) takes the same path.
    gateway.set_client_relay("intra", true).unwrap();
    remote::test_dns::set(host, &["127.0.0.1"]);
    assert_ne!(gateway.client_tools("intra", &Closed).await.unwrap_err().kind, "egress_blocked");
    remote::test_dns::set(host, &["169.254.169.254"]);
    let blocked = gateway.client_tools("intra", &Closed).await.unwrap_err();
    assert_eq!((blocked.kind, blocked.message.as_str()), ("egress_blocked", "The remote address violates the gateway's network policy."));
}

/// An agent's server: an internal literal is accepted pending; once approved, an internal answer reaches the network
/// at connect, and a later flip to a denied range is refused at every connect.
#[tokio::test]
async fn an_agent_server_may_be_internal_after_approval_and_a_denied_answer_is_refused_at_connect() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    gateway.agent_add_server(agent_def_with(&[], json!({"name": "lan", "url": "https://10.0.0.7/mcp"})), "sess-a").await.unwrap();
    assert!(raw_record(&gateway, "lan").pending());
    for url in ["https://169.254.169.254/mcp", "https://100.100.100.200/mcp", "https://[fd00:ec2::254]/mcp"] {
        // Refused while the definition is read, before anything is stored.
        assert_eq!(agent_def(json!({"name": "meta", "url": url})).unwrap_err().kind, "egress_blocked", "{url}");
    }
    let host = "agent-internal.gw.test";
    gateway.agent_add_server(agent_def_with(&[], json!({"name": "intra", "url": format!("https://{host}:9/mcp")})), "sess-a").await.unwrap();
    let hash = raw_record(&gateway, "intra").consent.definition_hash;
    let moved = gateway.approve("intra", Some(&hash), &|_, _| vec!["10.0.0.7".parse().unwrap()]).unwrap_err();
    assert!(moved.kind == "consent_required" && moved.message.contains("internal network"), "shown again with the new place first: {}", moved.message);
    gateway.approve("intra", Some(&hash), &|_, _| vec!["10.0.0.7".parse().unwrap()]).unwrap();
    assert!(raw_record(&gateway, "intra").added_by.as_ref().is_some_and(|by| by.approved_at.is_some()));
    remote::test_dns::set(host, &["127.0.0.1"]);
    let reached = gateway.discover("intra", &Closed).await.unwrap_err();
    assert_ne!(reached.kind, "egress_blocked", "{}", reached.message);
    for denied in DENIED {
        remote::test_dns::set(host, &[denied]);
        assert_eq!(gateway.discover("intra", &Closed).await.unwrap_err().kind, "egress_blocked", "{denied}");
    }
}

/// A record saved before the approval change: addedBy, no approvedAt, enabled, with cached tools.
#[test]
fn a_legacy_agent_record_is_pending_with_no_tools_after_load() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    gateway.agent_put(agent_def(json!({"name": "old", "program": "/bin/cat"})).unwrap(), "sess-a").unwrap();
    let file = temp.path().join("gateway-servers.json");
    let mut stored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let tool = serde_json::to_value(CatalogEntry {
        id: "old.t".into(), server: "old".into(), name: "t".into(), description: "d".into(),
        input_schema: json!({"type": "object"}), read_only: false, destructive: None, group: "old".into(),
    }).unwrap();
    stored["servers"][0]["enabled"] = json!(true);
    stored["servers"][0]["tools"] = json!([tool]);
    fs::write(&file, stored.to_string()).unwrap();
    // The legacy shape as it would be read without the load step: offered to every session.
    let raw: super::config::Store = serde_json::from_str(&stored.to_string()).unwrap();
    assert_eq!(Gateway::projection(&raw, &Default::default()).unwrap()["entries"], json!([]), "the projection filters pending itself");
    let reopened = Gateway::open(temp.path(), temp.path()).unwrap();
    assert!(reopened.entries().is_empty());
    let record = raw_record(&reopened, "old");
    assert!(record.pending() && !record.enabled && record.tools.is_empty());
    assert_eq!(reopened.record("old").err().unwrap().kind, "pending_approval");
}

/// The network shown beside Approve: loopback and an address of one of this Mac's own interfaces are "this Mac",
/// private / unique-local / CGNAT are "internal network", the rest "internet"; the most sensitive address wins.
#[test]
fn the_network_of_a_host_is_this_mac_internal_or_internet() {
    use std::net::IpAddr;
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let own = [ip("192.168.1.20"), ip("fe80::1")];
    let at = |list: &[&str]| super::remote::network_of(&list.iter().map(|s| ip(s)).collect::<Vec<_>>(), &own);
    assert_eq!(at(&["127.0.0.1"]), "this Mac");
    assert_eq!(at(&["::1"]), "this Mac");
    assert_eq!(at(&["::ffff:127.0.0.1"]), "this Mac");
    assert_eq!(at(&["192.168.1.20"]), "this Mac", "this Mac's own LAN address");
    assert_eq!(at(&["192.168.1.9"]), "internal network", "another machine on the same LAN");
    assert_eq!(at(&["10.0.0.7"]), "internal network");
    assert_eq!(at(&["100.64.0.1"]), "internal network");
    assert_eq!(at(&["fd12::1"]), "internal network");
    assert_eq!(at(&["93.184.216.34"]), "internet");
    assert_eq!(at(&["2606:2800:220:1::1"]), "internet");
    assert_eq!(at(&["93.184.216.34", "10.0.0.7"]), "internal network");
    assert_eq!(at(&["93.184.216.34", "127.0.0.1"]), "this Mac");
    // The real interfaces always include loopback.
    assert_eq!(super::remote::network_here(&[ip("127.0.0.1")]), "this Mac");
}

/// The network is stored with the pending record when the agent adds the server and is on its row, without any
/// resolving while the row is built.
#[tokio::test]
async fn a_pending_row_carries_the_network_of_its_host() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let def = agent_def(json!({"name": "local", "url": "http://localhost:9/mcp"})).unwrap();
    super::agent::host_verdict("http://127.0.0.1:9/mcp", &|_, _| vec![]).unwrap();
    gateway.agent_put_in(def, "sess-a", Some("this Mac")).unwrap();
    let rows = gateway.list();
    let row = &rows["servers"][0];
    assert_eq!(row["pending"], json!(true));
    assert_eq!(row["wants"]["network"], json!("this Mac"));
    assert_eq!(row["wants"]["host"], json!("localhost:9"));
    // A local program has no network.
    let program = agent_def(json!({"name": "prog", "program": "/bin/cat"})).unwrap();
    gateway.agent_put(program, "sess-a").unwrap();
    let rows = gateway.list();
    let prog = rows["servers"].as_array().unwrap().iter().find(|r| r["definition"]["name"] == "prog").unwrap();
    assert!(prog["wants"]["network"].is_null());
}

// ---- local servers started by a package runner ----

/// A stdio MCP server in one file with no dependencies, so `uv run --script` starts it without any network.
const TINY_SERVER: &str = r#"
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    if m["method"] == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "tiny", "version": "1"}}
    elif m["method"] == "tools/list":
        r = {"tools": [{"name": "ping", "description": "p", "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

#[tokio::test]
async fn a_uv_server_starts_under_the_sandbox() {
    if !Path::new("/usr/bin/sandbox-exec").is_file() || !Path::new("/opt/homebrew/bin/uv").is_file() {
        eprintln!("SKIP: needs /usr/bin/sandbox-exec and /opt/homebrew/bin/uv");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap().join("home");
    fs::create_dir_all(&home).unwrap();
    let state = fs::canonicalize(temp.path()).unwrap().join("state");
    fs::create_dir_all(&state).unwrap();
    let script = home.join("tiny.py");
    fs::write(&script, TINY_SERVER).unwrap();
    let gateway = Gateway::open(&state, &home).unwrap();
    let def: Definition = serde_json::from_value(json!({
        "name": "tiny", "kind": "stdio", "command": "/opt/homebrew/bin/uv",
        "args": ["run", "--no-project", "--script", script.to_string_lossy()],
        "sandbox": {"enabled": true, "paths": [script.to_string_lossy()]}
    })).unwrap();
    gateway.put(def.clone(), Some(&def.fingerprint().unwrap())).unwrap();
    let got = gateway.discover("tiny", &Closed).await;
    assert!(got.is_ok(), "{:?}", got.err().map(|e| e.message));
}

/// Live proof, needs the network and the runners: a package server fetched and run under the sandbox with an
/// empty home directory. `cargo test -p muya-core --lib gateway::downstream::tests::live -- --ignored --nocapture`
async fn live_package_server(name: &str, command: &str, args: Value, expect_in_private: &str) {
    if !Path::new("/usr/bin/sandbox-exec").is_file() || (Path::new(command).is_absolute() && !Path::new(command).is_file()) {
        eprintln!("SKIP: needs /usr/bin/sandbox-exec and {command}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let (home, state) = (root.join("home"), root.join("state"));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&state).unwrap();
    let gateway = Gateway::open(&state, &home).unwrap();
    let def: Definition = serde_json::from_value(json!({
        "name": name, "kind": "stdio", "command": command, "args": args,
        "sandbox": {"enabled": true, "paths": []}
    })).unwrap();
    gateway.put(def.clone(), Some(&def.fingerprint().unwrap())).unwrap();
    let got = gateway.discover(name, &Closed).await;
    got.unwrap_or_else(|e| panic!("{}", e.message));
    let count = gateway.list()["servers"][0]["toolCount"].as_u64().unwrap();
    eprintln!("LIVE {name}: initialize + tools/list ok, {count} tools");
    assert!(count > 0);
    assert!(state.join("sandbox-runtimes").join(expect_in_private).exists(), "the runner used Muya's private folder");
    let leftovers: Vec<_> = fs::read_dir(&home).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != ".claude").collect();
    assert!(leftovers.is_empty(), "the real home was written to: {leftovers:?}");
}

#[tokio::test]
#[ignore]
async fn live_uvx_server_starts_under_the_sandbox() {
    live_package_server("uvx-time", "/opt/homebrew/bin/uvx", json!(["mcp-server-time"]), "uv/tools").await;
}

#[tokio::test]
#[ignore]
async fn live_npx_server_starts_under_the_sandbox() {
    live_package_server("npx-memory", "/opt/homebrew/bin/npx", json!(["-y", "@modelcontextprotocol/server-memory"]), "npm/cache").await;
}

#[tokio::test]
#[ignore]
async fn live_bunx_server_starts_under_the_sandbox() {
    live_package_server("bunx-memory", "bunx", json!(["@modelcontextprotocol/server-memory"]), "bun/cache").await;
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn runtime_table_gives_each_runner_private_writable_folders() {
    use super::process::{runtime_setup, Grant, Runtime};
    let home = Path::new("/h");
    let private = Path::new("/p/sandbox-runtimes");
    let g = |name: &str, env: &[(&str, &str)]| -> Runtime {
        let env: Vec<_> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        runtime_setup(home, private, Path::new("/p/state/work/srv"), &names(&[name]), &env)
    };
    let paths = |grants: &[Grant], write: bool| -> Vec<String> {
        grants.iter().filter(|x| x.write == write).map(|x| x.path.to_string_lossy().into_owned()).collect()
    };
    let var = |r: &Runtime, key: &str| r.env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    for runner in ["uv", "uvx"] {
        let r = g(runner, &[]);
        assert_eq!(
            paths(&r.grants, true),
            ["/p/sandbox-runtimes/uv/cache", "/p/sandbox-runtimes/uv/tools", "/p/sandbox-runtimes/uv/bin", "/p/sandbox-runtimes/uv/python"]
        );
        for (key, dir) in [("UV_CACHE_DIR", "cache"), ("UV_TOOL_DIR", "tools"), ("UV_TOOL_BIN_DIR", "bin"), ("UV_PYTHON_INSTALL_DIR", "python")] {
            assert_eq!(var(&r, key).as_deref(), Some(&*format!("/p/sandbox-runtimes/uv/{dir}")));
        }
        let read = paths(&r.grants, false);
        for p in ["/h/.cache/uv", "/h/.local/share/uv", "/h/.local/bin"] {
            assert!(read.contains(&p.to_string()), "{p} must stay readable");
        }
    }
    let npx = g("npx", &[]);
    assert_eq!(paths(&npx.grants, true), ["/p/sandbox-runtimes/npm/cache"]);
    assert_eq!(var(&npx, "npm_config_cache").as_deref(), Some("/p/sandbox-runtimes/npm/cache"));
    assert!(paths(&g("node", &[]).grants, false).contains(&"/h/.nvm".to_string()));
    let bun = g("bunx", &[]);
    assert_eq!(paths(&bun.grants, true), ["/p/sandbox-runtimes/bun/cache"]);
    // Only bun needs the folders above its working directory, and only to look at them.
    let above = |r: &Runtime| r.grants.iter().filter(|x| x.exact).map(|x| x.path.to_string_lossy().into_owned()).collect::<Vec<_>>();
    assert_eq!(above(&bun), ["/p/state/work", "/p/state", "/p"]);
    assert!(above(&g("uv", &[])).is_empty() && above(&g("npx", &[])).is_empty());
    assert_eq!(var(&bun, "BUN_INSTALL_CACHE_DIR").as_deref(), Some("/p/sandbox-runtimes/bun/cache"));
    assert!(paths(&g("pipx", &[]).grants, true).is_empty());
    assert!(g("python3", &[]).grants.is_empty() && g("/bin/cat", &[]).env.is_empty());
    // The operator's real folders are never writable, and nothing under home is granted whole.
    for r in ["uv", "npx", "bunx", "pipx"] {
        assert!(g(r, &[]).grants.iter().all(|x| x.path != home && !(x.write && x.path.starts_with(home))));
    }
    // Several names for one runtime (command and what it resolves to) do not repeat grants.
    let twice = runtime_setup(home, private, Path::new("/p/state/work/srv"), &names(&["uvx", "uv"]), &[]);
    assert_eq!(twice, g("uv", &[]));
    // A folder the operator chose wins: no override of the variable, and that folder is writable.
    let own = g("uv", &[("UV_CACHE_DIR", "/elsewhere/uvc")]);
    assert!(var(&own, "UV_CACHE_DIR").is_none());
    assert!(paths(&own.grants, true).contains(&"/elsewhere/uvc".to_string()));
    assert!(var(&own, "UV_TOOL_DIR").is_some());
    // A relative one grants nothing and is still not overridden.
    let rel = g("uv", &[("UV_CACHE_DIR", "relative")]);
    assert!(var(&rel, "UV_CACHE_DIR").is_none() && !paths(&rel.grants, true).iter().any(|p| p.contains("relative")));
}

#[test]
fn the_init_hint_depends_on_whether_a_write_or_a_read_failed() {
    use super::process::init_failure;
    let home = Path::new("/home/someone");
    let write = init_failure(
        "uvx",
        "error: Could not create temporary file | Caused by: Operation not permitted (os error 1) at path \"/home/someone/.local/share/uv/tools/.tmpX\"",
        home,
    );
    assert!(write.contains("blocks it from writing") && write.contains("turn the sandbox off"), "{write}");
    assert!(!write.contains("add it under Sandbox paths"), "{write}");
    assert!(!write.contains("/home/someone") && write.contains("~/.local/share/uv"), "{write}");
    let read = init_failure("node", "Error: EPERM: operation not permitted, scandir '/x'", home);
    assert!(read.contains("add it under Sandbox paths"), "{read}");
    let plain = init_failure("srv", "", home);
    assert!(plain.contains("Sandbox paths") && !plain.contains("Last output"));
}

/// A runtime folder never reopens a credential folder: the deny rules come after the grants.
#[test]
fn failed_opens_and_ambiguous_denials_do_not_assume_a_write() {
    use super::process::init_failure;
    for line in [
        "python3: can't open file '/x/server.py': [Errno 1] Operation not permitted",
        "Cannot open '/x/server.py': Permission denied",
        "Can't open '/x/server.py': EPERM",
        "Unable to open '/x/server.py': EACCES",
        "Cannot find module '/x/server.py': EPERM",
    ] {
        let hint = init_failure("server", line, Path::new("/test-home"));
        assert!(hint.contains("add it under Sandbox paths") && hint.contains("/x/server.py"), "{hint}");
        assert!(!hint.contains("writing") && !hint.contains("turn the sandbox off"), "{hint}");
    }
    let hint = init_failure("server", "EPERM: operation not permitted, open '/x/server.py'", Path::new("/test-home"));
    assert!(hint.contains("Start with Sandbox paths") && hint.contains("trying to write") && hint.contains("/x/server.py"), "{hint}");
}

#[test]
fn a_runtime_grant_cannot_reach_a_credential_folder() {
    use super::process::{profile_for_test, runtime_setup};
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap();
    let work = home.join("work");
    fs::create_dir_all(&work).unwrap();
    let secret_dir = home.join(".ssh/cache");
    fs::create_dir_all(&secret_dir).unwrap();
    fs::write(secret_dir.join("key"), "TOPSECRET").unwrap();
    let grants = runtime_setup(&home, &home.join("private"), &work, &names(&["uv"]), &[("UV_CACHE_DIR".into(), secret_dir.to_string_lossy().into())]).grants;
    let profile = profile_for_test(&home, &work, Path::new("/bin/cat"), &grants);
    let grant_at = profile.find(&*secret_dir.to_string_lossy()).expect("grant is in the profile");
    let deny_at = profile.rfind(&*format!("(deny file-read* file-write* (subpath {}", json!(home.join(".ssh").to_string_lossy()))).expect("deny is in the profile");
    assert!(grant_at < deny_at, "the deny must come after the grant");
    if !Path::new("/usr/bin/sandbox-exec").is_file() {
        eprintln!("SKIP: no sandbox-exec");
        return;
    }
    let run = |args: &[&str]| std::process::Command::new("/usr/bin/sandbox-exec").arg("-p").arg(&profile).args(args).output().unwrap();
    let read = run(&["/bin/cat", &secret_dir.join("key").to_string_lossy()]);
    assert!(!read.status.success() && !String::from_utf8_lossy(&read.stdout).contains("TOPSECRET"));
    let write = run(&["/bin/sh", "-c", &format!("echo x > {}", secret_dir.join("new").to_string_lossy())]);
    assert!(!write.status.success() && !secret_dir.join("new").exists());
}

#[test]
fn the_last_stderr_lines_are_shown_and_secrets_are_redacted() {
    use super::process::stderr_summary;
    let secrets: Vec<Secret> = vec![("api".into(), Zeroizing::new("hunter2-secret".to_string()))];
    let out = stderr_summary(b"one\n\n two \nthree hunter2-secret\x1b[31m\nfour\n", &secrets);
    assert!(!out.contains("hunter2-secret") && !out.contains('\x1b'), "{out}");
    assert!(out.contains("three") && out.contains("four") && !out.contains("one"), "{out}");
    assert_eq!(stderr_summary(b"", &secrets), "");
}

/// A server whose `nap` answers after `ms`; its process counts the calls.
async fn napping() -> (tempfile::TempDir, std::sync::Arc<Gateway>) {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
import json, sys, time
n = 0
for line in sys.stdin:
    q = json.loads(line)
    if "id" not in q: continue
    if q["method"] == "initialize":
        r = {"protocolVersion": q["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "n", "version": "1"}}
    elif q["method"] == "tools/list":
        r = {"tools": [{"name": "nap", "inputSchema": {"type": "object"}}]}
    else:
        n += 1
        time.sleep(q["params"]["arguments"]["ms"] / 1000)
        r = {"content": [{"type": "text", "text": f"woke up {n}"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": r}), flush=True)
"#;
    let gateway = Gateway::open(dir.path(), dir.path()).unwrap();
    let definition = serde_json::from_value(json!({"name": "nap", "kind": "stdio", "command": "/usr/bin/python3",
        "args": ["-c", script], "sandbox": {"enabled": false, "paths": []}})).unwrap();
    gateway.put_own(definition).await.unwrap();
    (dir, gateway)
}

fn text(result: Result<Value>) -> String {
    result.unwrap()["content"][0]["text"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_long_call_goes_on_and_its_result_is_given_later() {
    let (_dir, gateway) = napping().await;
    gateway.set_reply_wait(Duration::from_millis(300));
    let run = async |id: &str, ms: u64, who: &str| gateway.run_audited(id, &json!({"ms": ms}), &NoVault, false, who).await;
    assert_eq!(text(run("nap.nap", 1, "a").await.result), "woke up 1");

    let first = text(run("nap.nap", 1000, "a").await.result);
    let id = first.split('"').find(|s| s.starts_with("muya-call.")).expect(&first).to_owned();
    assert!(first.contains("still running") && first.contains("run_tool"), "{first}");
    // Only the session that made the call gets the result.
    assert_eq!(run(&id, 0, "b").await.result.unwrap_err().kind, "not_found");
    // An agent that may only read can start a tool that only reads, so it can ask for the result too.
    assert!(gateway.run_reads(&id) && !gateway.run_reads("nap.nap"));
    let again = run(&id, 0, "a").await;
    assert!(text(again.result).contains(&id));
    assert_eq!(again.id.as_deref(), Some("nap.nap"));
    gateway.set_reply_wait(Duration::from_secs(5));
    // The tool ran once, and a lost answer can be asked for again.
    assert_eq!(text(run(&id, 0, "a").await.result), "woke up 2");
    assert_eq!(text(run(&id, 0, "a").await.result), "woke up 2");
    assert_eq!(run("muya-call.0", 0, "a").await.result.unwrap_err().kind, "not_found");
}

#[tokio::test]
async fn a_long_call_ends_with_its_server_and_the_app_waits_no_longer() {
    let (_dir, gateway) = napping().await;
    gateway.set_reply_wait(Duration::from_millis(200));
    // The page's own test of a tool has nobody who would come back.
    let r = gateway.run_audited("nap.nap", &json!({"ms": 600}), &NoVault, false, "muya-app").await;
    assert_eq!(r.result.unwrap_err().kind, "timeout");
    let first = text(gateway.run_audited("nap.nap", &json!({"ms": 60000}), &NoVault, false, "a").await.result);
    let id = first.split('"').find(|s| s.starts_with("muya-call.")).expect(&first).to_owned();
    gateway.set_reply_wait(Duration::from_secs(5));
    gateway.remove("nap").unwrap();
    let at = Instant::now();
    let r = gateway.run_audited(&id, &json!({}), &NoVault, false, "a").await;
    assert_eq!(r.result.unwrap_err().kind, "server_unavailable");
    assert!(at.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn a_server_is_prepared_first_and_the_reason_of_a_failure_is_given() {
    let (_dir, gateway) = napping().await;
    assert_eq!(text(gateway.run_audited("nap.nap", &json!({"ms": 1}), &NoVault, false, "a").await.result), "woke up 1");
    gateway.on_prepare(Box::new(|name| Err(format!("{name} cannot start"))));
    // It runs already, so there is nothing to prepare.
    assert_eq!(text(gateway.run_audited("nap.nap", &json!({"ms": 1}), &NoVault, false, "a").await.result), "woke up 2");
    gateway.enable("nap", false).unwrap();
    gateway.enable("nap", true).unwrap();
    let r = gateway.run_audited("nap.nap", &json!({"ms": 1}), &NoVault, false, "a").await;
    assert!(r.result.unwrap_err().message.contains("nap cannot start"));
}

#[test]
fn the_card_names_the_whole_address_and_no_query_value() {
    let shown = |url: &str| super::agent::wants(&agent_def(json!({"name": "web", "url": url})).unwrap(), Some("internet"))["address"].clone();
    assert_eq!(shown("https://shared.example/tenant-a/mcp"), "https://shared.example/tenant-a/mcp");
    assert_eq!(shown("https://shared.example:8443/"), "https://shared.example:8443/");
}
