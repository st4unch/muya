//! Providers proposed by agents (docs/prd-agent-model-providers.md AC-41 to AC-46, §7.2): the real `muyad`, its broker
//! and MCP sidecar, and agents in real tabs. `cargo build -p muya-mcp --bin muya-ssh-mcp` first, then
//! `cargo test -p muyad --features test-hooks --test model_providers_propose`.
#![cfg(feature = "test-hooks")]

#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use daemon::{Daemon, Options};
use muya_proto::{Control, Decoder, Frame, Role};
use rig::{wait_until, Provider, KEY, MODEL, SOON};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HOST: &str = "models.example.test";
/// The tail of every made-up key, which must be found nowhere afterwards.
const MARK: &str = "SENTINELpropose0815abcdef";

/// The stand-in `claude`: its session list is a file of the test, and a background run calls Muya's tools on request.
const CLAUDE: &str = r#"#!/bin/sh
case "$1" in
  agents) cat "$HOME/registry" 2>/dev/null || echo '[]'; exit 0;;
  --help) echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0;;
  auth) echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0;;
esac
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in *PROVIDERCALLS*) SIDECAR --agent < "$HOME/calls" > "$HOME/agent-out";; esac
  case "$line" in *'"type":"user"'*) echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}';; esac
done
"#;

fn sidecar() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp")
}

/// A shell in a tab that sends what the test puts beside it, so that its requests come from inside the tab.
struct Tab {
    at: PathBuf,
    n: std::cell::Cell<u32>,
}

impl Tab {
    fn run(&self, ext: &str, input: &str) -> String {
        self.n.set(self.n.get() + 1);
        let (name, tmp) = (format!("c{}", self.n.get()), self.at.join("next.tmp"));
        std::fs::write(&tmp, input).unwrap();
        std::fs::rename(&tmp, self.at.join(format!("{name}.{ext}"))).unwrap();
        let out = self.at.join(format!("{name}.out"));
        wait_until("an answer in the tab", SOON, || out.exists());
        std::fs::read_to_string(out).unwrap()
    }

    fn op(&self, op: &str, arguments: Value) -> Value {
        let out = self.run("req", &format!("{}\n", json!({"op": op, "arguments": arguments})));
        serde_json::from_str(out.trim()).unwrap_or_else(|_| panic!("not JSON: {out}"))
    }

    fn propose(&self, arguments: Value) -> Value {
        self.op("model_provider_propose", arguments)
    }

    /// A call through the real MCP sidecar: the text and whether it is an error.
    fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let out = self.run("mcp", &format!("{call}\n"));
        let v = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["id"] == 1).unwrap_or_else(|| panic!("no reply: {out}"));
        let texts: Vec<&str> = v["result"]["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        (texts.join("\n"), v["result"]["isError"] == true)
    }
}

struct World {
    d: Daemon,
    dns: PathBuf,
    events: Arc<Mutex<Vec<(String, Value)>>>,
    app: UnixStream,
    spawned: std::sync::mpsc::Receiver<u64>,
    registry: std::cell::RefCell<Vec<Value>>,
    /// Holds the lookup file of the daemon; removed with the test.
    _names: tempfile::TempDir,
}

fn entry(session: &str, pid: i32, name: &str) -> Value {
    json!({"sessionId": session, "pid": pid, "kind": "interactive", "cwd": "/tmp", "name": name, "status": "idle"})
}

fn world() -> World {
    let names = rig::short_dir();
    let dns = rig::dns_file(names.path(), json!({ HOST: ["127.0.0.1"] }));
    let mut d = Daemon::start(Options { env: vec![("MUYA_TEST_MODEL_DNS", dns.display().to_string())], ..Default::default() });
    // Everything runs with the debug log switched on, so that "in no log" covers it.
    std::fs::create_dir_all(d.home().join(".claude")).unwrap();
    std::fs::write(d.home().join(".claude/muya-settings.json"), r#"{"debugLogging":true}"#).unwrap();
    d.restart();
    let claude = d.home().join("bin/claude");
    std::fs::write(&claude, CLAUDE.replace("SIDECAR", sidecar().to_str().unwrap())).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A session Claude knows but that runs in no tab of this daemon.
    let registry = vec![entry("sess-S", std::process::id() as i32, "Outside")];

    // The app: it stays attached and notes the events.
    let mut app = UnixStream::connect(d.path("m.sock")).unwrap();
    app.write_all(&Frame::Control(muya_proto::hello(Role::App, "propose-test")).encode()).unwrap();
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let (ready, is_ready) = std::sync::mpsc::channel();
    let (told, spawned) = std::sync::mpsc::channel();
    let (mut read, seen) = (app.try_clone().unwrap(), events.clone());
    std::thread::spawn(move || {
        let (mut dec, mut buf) = (Decoder::default(), [0u8; 65536]);
        loop {
            let n = match read.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            dec.push(&buf[..n]);
            while let Ok(Some(frame)) = dec.next_frame() {
                match frame {
                    Frame::Control(Control::Welcome { .. }) => drop(ready.send(())),
                    Frame::Control(Control::Spawned { id, .. }) => drop(told.send(id)),
                    Frame::Control(Control::Event { name, payload }) => seen.lock().unwrap().push((name, serde_json::from_str(&payload).unwrap_or(Value::Null))),
                    _ => {}
                }
            }
        }
    });
    is_ready.recv_timeout(SOON).expect("welcome");
    let w = World { d, dns, events, app, spawned, registry: registry.into(), _names: names };
    w.write_registry();
    w
}

impl World {
    fn write_registry(&self) {
        std::fs::write(self.d.home().join("registry"), Value::Array(self.registry.borrow().clone()).to_string()).unwrap();
    }

    /// A tab whose shell is the Claude session `session`, named `name`; None: a tab no agent is known in.
    fn tab(&self, session: &str, name: Option<&str>) -> Tab {
        let at = self.d.path(&format!("tab-{session}"));
        std::fs::create_dir_all(&at).unwrap();
        let (sock, home, side) = (self.d.path("b.sock").display().to_string(), self.d.home().display().to_string(), sidecar().display().to_string());
        let script = format!(
            r#"echo $$ > pid.part; mv pid.part pid
while :; do
  for f in *.req; do [ -f "$f" ] || continue; n="${{f%.req}}"; /usr/bin/nc -U -w 15 '{sock}' < "$f" > "$n.part"; rm -f "$f"; mv "$n.part" "$n.out"; done
  for f in *.mcp; do [ -f "$f" ] || continue; n="${{f%.mcp}}"; HOME='{home}' MUYA_SSH_BROKER_SOCK='{sock}' '{side}' < "$f" > "$n.part"; rm -f "$f"; mv "$n.part" "$n.out"; done
  sleep 0.05
done"#
        );
        let spawn = Control::Spawn { argv: vec!["/bin/sh".into(), "-c".into(), script], cwd: at.display().to_string(), env: vec![], cols: 80, rows: 24, uuid: None };
        (&self.app).write_all(&Frame::Control(spawn).encode()).unwrap();
        self.spawned.recv_timeout(SOON).expect("spawned");
        wait_until("the tab's shell", SOON, || at.join("pid").exists());
        let pid: i32 = std::fs::read_to_string(at.join("pid")).unwrap().trim().parse().unwrap();
        if let Some(name) = name {
            // Ahead of the test process, which in this harness is an ancestor of every tab.
            self.registry.borrow_mut().insert(0, entry(session, pid, name));
            self.write_registry();
        }
        Tab { at, n: Default::default() }
    }

    fn lookups(&self) -> usize {
        std::fs::read_to_string(format!("{}.log", self.dns.display())).unwrap_or_default().lines().count()
    }

    fn all(&self) -> Value {
        self.d.config("get", json!({})).unwrap()
    }

    fn providers(&self) -> Vec<Value> {
        self.all()["providers"].as_array().unwrap().clone()
    }

    fn proposed_events(&self) -> Vec<Value> {
        self.events.lock().unwrap().iter().filter(|(n, _)| n == "muya://model-provider-proposed").map(|(_, p)| p.clone()).collect()
    }

    fn stored(&self) -> Vec<u8> {
        std::fs::read(self.d.state().join("agent-config.json")).unwrap_or_default()
    }

    fn audit(&self) -> Vec<Value> {
        let mut rows = vec![];
        for f in std::fs::read_dir(self.d.home().join(".claude/muya-audit")).into_iter().flatten().flatten() {
            rows.extend(std::fs::read_to_string(f.path()).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()));
        }
        rows
    }
}

fn draft(name: &str, url: &str) -> Value {
    json!({"name": name, "api": "openai-completions", "url": url, "models": [{"id": MODEL}]})
}

fn remote() -> String {
    format!("https://{HOST}/v1")
}

fn with(mut v: Value, more: Value) -> Value {
    daemon::merge(&mut v, more);
    v
}

fn id_of(answer: &Value) -> String {
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["status"], "pending", "{answer}");
    answer["id"].as_str().unwrap().into()
}

fn error_of(answer: &Value) -> String {
    assert_eq!(answer["ok"], false, "{answer}");
    answer["error"].as_str().unwrap().into()
}

#[test]
fn ac41_a_proposal_waits_and_nothing_is_contacted_or_looked_up() {
    let w = world();
    // Muya's auto-allow, switched on.
    let prefs = w.d.home().join("Library/Application Support/MuyaNative");
    std::fs::create_dir_all(&prefs).unwrap();
    std::fs::write(prefs.join("prefs.json"), r#"{"autoApprove":true}"#).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let tab = w.tab("sess-A", Some("docs tab"));
    // http:// on purpose: its rules need the name resolved, which waits for the operator.
    let url = format!("http://{HOST}:{}/v1", server.local_addr().unwrap().port());
    let args = with(draft("Example proxy", &url), json!({"note": "The proxy this tab uses", "headerNames": ["X-Team"], "models": [{"id": MODEL, "contextWindow": 64000}]}));
    let (said, failed) = tab.tool("model_provider_propose", args);
    assert!(!failed, "{said}");
    assert!(said.contains("Muya › Agents › Configuration") && said.contains("enter the key there") && said.contains("pending"), "{said}");

    std::thread::sleep(Duration::from_secs(10));
    assert_eq!(w.lookups(), 0, "no lookup for a proposal");
    assert!(server.accept().is_err(), "no connection for a proposal");
    let p = w.providers().remove(0);
    assert_eq!((&p["state"], &p["approval"], &p["source"]), (&json!("pending"), &json!("pending"), &json!("agent")), "{p}");
    assert_eq!((&p["proposedBy"]["session"], &p["proposedBy"]["note"]), (&json!("docs tab"), &json!("The proxy this tab uses")), "{p}");
    assert!(p["proposedBy"].get("by").is_none(), "the session's identity is not shown");
    assert_eq!((&p["headerNames"], &p["models"][0]["contextWindow"], &p["enabled"]), (&json!(["x-team"]), &json!(64000), &json!(true)));
    assert_eq!(w.all()["piDefaultModel"], "", "a proposal is never the default");
    let e = w.d.config("setDefault", json!({"model": format!("{}/{MODEL}", p["id"].as_str().unwrap())})).unwrap_err();
    assert!(e.starts_with("NOT_FOUND"), "{e}");
    let events = w.proposed_events();
    assert_eq!(events, [json!({"id": p["id"], "name": "Example proxy", "session": "docs tab", "approvalNeeded": true})]);
    let rows: Vec<Value> = w.audit().into_iter().filter(|r| r["tool"] == "model_provider.propose").collect();
    assert_eq!(rows.len(), 1);
    assert_eq!((&rows[0]["provider"], &rows[0]["session"], &rows[0]["keyFrom"]), (&p["id"], &json!("sess-A"), &json!(false)));
    let line = rows[0].to_string();
    assert!(!line.contains(HOST) && !line.contains("proxy this tab"), "names only: {line}");

    // The click on "Review".
    assert_eq!(w.d.config("place", json!({"id": p["id"]})).unwrap()["place"], "this Mac");
    assert!(w.lookups() >= 1);
}

#[test]
fn ac41_text_from_an_agent_is_cleaned_and_cut() {
    let w = world();
    let tab = w.tab("sess-A", Some("do\u{202e}cs\u{200b}\ntab\u{7}"));
    let name = format!("Ex\u{2066}ample\u{200d}\n\tproxy{}", "x".repeat(200));
    let note = format!("first\nsecond\u{202e} \u{feff}third {}", "n".repeat(400));
    id_of(&tab.propose(with(draft(&name, &remote()), json!({"note": note}))));
    let p = w.providers().remove(0);
    let shown = [p["name"].as_str().unwrap(), p["proposedBy"]["note"].as_str().unwrap(), p["proposedBy"]["session"].as_str().unwrap()];
    assert!(shown[0].starts_with("Example proxyxxx") && shown[0].chars().count() == 64, "{shown:?}");
    assert!(shown[1].starts_with("first second third nnn") && shown[1].chars().count() == 200, "{shown:?}");
    assert!(!shown.iter().any(|s| s.chars().any(|c| c.is_control() || ('\u{200b}'..='\u{206f}').contains(&c) || c == '\u{feff}')), "{shown:?}");
}

#[test]
fn ac41_waiting_proposals_are_limited_and_replace_only_their_own() {
    let w = world();
    w.d.provider("Operator proxy", "https://operator.example.test/v1", json!({"auth": "none"}), json!({}));
    let own = w.providers().remove(0);
    let (a, b, c) = (w.tab("sess-A", Some("a")), w.tab("sess-B", Some("b")), w.tab("sess-C", Some("c")));

    let e = error_of(&a.propose(draft("operator PROXY", &remote())));
    assert!(e.starts_with("NAME_TAKEN"), "{e}");
    assert_eq!(w.providers(), [own.clone()], "an existing provider is never changed");

    let first = id_of(&a.propose(draft("one", &remote())));
    for name in ["two", "three"] {
        id_of(&a.propose(draft(name, &remote())));
    }
    let e = error_of(&a.propose(draft("four", &remote())));
    assert!(e.starts_with("LIMIT: 3 proposals of this session"), "{e}");

    // The same name from the same session replaces: one record, the same id, a new rev.
    let before = w.providers().into_iter().find(|p| p["id"] == first.as_str()).unwrap();
    assert_eq!(id_of(&a.propose(draft("One", "https://other.example.test/v1"))), first);
    let after = w.providers().into_iter().find(|p| p["id"] == first.as_str()).unwrap();
    assert!(after["rev"] != before["rev"] && after["baseUrl"] == "https://other.example.test/v1", "{after}");
    assert_eq!(w.providers().len(), 4);
    // The identical draft again is nothing to tell the operator about.
    let told = w.proposed_events().len();
    assert_eq!(id_of(&a.propose(draft("One", "https://other.example.test/v1"))), first);
    assert_eq!(w.proposed_events().len(), told);
    // Another session cannot take that name.
    assert!(error_of(&b.propose(draft("one", &remote()))).starts_with("NAME_TAKEN"));

    for name in ["b1", "b2", "b3"] {
        id_of(&b.propose(draft(name, &remote())));
    }
    id_of(&c.propose(draft("c1", &remote())));
    let last = id_of(&c.propose(draft("c2", &remote())));
    let e = error_of(&c.propose(draft("c3", &remote())));
    assert!(e.starts_with("LIMIT: 8 proposals"), "{e}");
    assert_eq!(w.providers().len(), 9);
    assert_eq!(w.providers()[0], own);

    w.d.config("reject", json!({"id": last})).unwrap();
    id_of(&c.propose(draft("c3", &remote())));
    // An approved one is no proposal any more, so its name is taken for its own session too.
    w.d.config("approve", json!({"id": first, "shown": w.d.view_of(&first)["rev"], "place": "unknown", "provider": {"auth": "none"}})).unwrap();
    let e = error_of(&a.propose(draft("one", "https://third.example.test/v1")));
    assert!(e.starts_with("NAME_TAKEN"), "{e}");
    assert_eq!(w.d.view_of(&first)["baseUrl"], "https://other.example.test/v1");
}

#[test]
fn ac42_a_start_with_a_model_of_a_pending_provider_is_refused() {
    let w = world();
    let tab = w.tab("sess-A", Some("a"));
    let id = id_of(&tab.propose(with(draft("Example proxy", "http://127.0.0.1:9/v1"), json!({"auth": "none"}))));
    let model = format!("{id}/{MODEL}");
    let e = w.d.start_agent("one", "hello", json!({"engine": "pi", "model": model})).unwrap_err();
    assert!(e.contains(&format!("{id} waits for your approval")) && !e.contains("Example proxy"), "{e}");
    let (said, failed) = tab.tool("start_background_agent", json!({"name": "two", "task": "hello", "cwd": w.d.work(), "engine": "pi", "model": model}));
    assert!(failed && said.contains("waits for your approval"), "{said}");
    assert!(w.d.starts().is_empty() && w.d.claude_starts() == 0, "nothing was started, on no other engine either");
    let models = std::fs::read_to_string(w.d.pi_folder().join("models.json")).unwrap_or_default();
    assert!(!models.contains(&id), "{models}");
}

#[test]
fn ac43_approval_needs_the_current_rev_and_place_and_then_a_run_works() {
    let w = world();
    w.d.set_up_vault();
    let fake = Provider::start(w.d.dir.path(), "fake", None);
    let tab = w.tab("sess-A", Some("a"));
    let url = format!("http://127.0.0.1:{}/v1", fake.port);
    let id = id_of(&tab.propose(draft("Example proxy", &url)));
    let old = w.d.view_of(&id)["rev"].clone();
    std::thread::sleep(Duration::from_millis(5));
    id_of(&tab.propose(with(draft("Example proxy", &url), json!({"note": "changed while the sheet was open"}))));
    let approve = |shown: &Value, place: &str| w.d.config("approve", json!({"id": id, "shown": shown, "place": place, "key": KEY}));
    let shown = w.d.view_of(&id)["rev"].clone();
    for (rev, place) in [(&old, "this Mac"), (&shown, "internet"), (&shown, "")] {
        let e = approve(rev, place).unwrap_err();
        assert!(e.starts_with("CHANGED"), "{e}");
        assert_eq!(w.d.view_of(&id)["state"], "pending");
    }
    assert!(fake.log().is_empty(), "nothing was sent before the approval");
    assert_eq!(approve(&shown, "this Mac").unwrap()["provider"]["state"], "ready");
    let (_, reply) = w.d.run_agent("one", "hello", json!({"engine": "pi", "model": format!("{id}/{MODEL}")}));
    assert!(!reply.is_empty());
    assert!(fake.log().iter().any(|l| l.to_string().contains(KEY)), "the provider got the operator's key");
}

#[test]
fn ac43_a_host_that_moved_since_it_was_shown_leaves_it_pending() {
    let w = world();
    let tab = w.tab("sess-A", Some("a"));
    let id = id_of(&tab.propose(with(draft("Example proxy", &remote()), json!({"auth": "none"}))));
    assert_eq!(w.d.config("place", json!({"id": id})).unwrap()["place"], "this Mac");
    rig::dns_file(w.dns.parent().unwrap(), json!({ HOST: ["10.1.2.3"] }));
    let approve = |place: &str| w.d.config("approve", json!({"id": id, "shown": w.d.view_of(&id)["rev"], "place": place}));
    let e = approve("this Mac").unwrap_err();
    assert!(e.starts_with("CHANGED"), "{e}");
    assert_eq!(w.d.view_of(&id)["state"], "pending");
    assert_eq!(approve("internal network").unwrap()["provider"]["state"], "ready");
}

#[test]
fn ac44_a_background_agent_with_all_tools_gets_neither_tool() {
    let w = world();
    let tools = ["model_provider_propose", "model_provider_list"];
    let list = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list", "params": {}});
    let call = |id: u32, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let calls = [list, call(1, tools[0], draft("Example proxy", &remote())), call(2, tools[1], json!({})), call(3, "run_tool", json!({"id": "muya.model_provider_propose", "arguments": draft("Other", &remote())}))];
    std::fs::write(w.d.home().join("calls"), calls.map(|c| c.to_string()).join("\n") + "\n").unwrap();
    w.d.run_agent("one", "PROVIDERCALLS", json!({"engine": "claude", "tools": ["all"]}));
    let out = std::fs::read_to_string(w.d.home().join("agent-out")).unwrap();
    let answer = |id: u32| out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["id"] == id).unwrap_or_else(|| panic!("no reply {id}: {out}"));
    let seen: Vec<String> = answer(0)["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().into()).collect();
    assert!(seen.iter().any(|n| n == "list_secrets"), "it has the tools of `all`: {seen:?}");
    assert!(!seen.iter().any(|n| tools.contains(&n.as_str())), "{seen:?}");
    for id in [1, 2] {
        let v = answer(id);
        let said = v["result"]["content"][0]["text"].as_str().unwrap_or_default();
        assert!(v["result"]["isError"] == true && said.starts_with("FORBIDDEN"), "{id}: {v}");
    }
    // Through run_tool the tool does not exist for it.
    assert_eq!(answer(3)["result"]["isError"], true);
    assert!(w.stored().is_empty() && w.proposed_events().is_empty());
    // Nor can they be attached by name.
    for name in tools {
        let e = w.d.start_agent("two", "hello", json!({"engine": "claude", "tools": [name]})).unwrap_err();
        assert!(e.contains("cannot be attached"), "{e}");
    }
}

#[test]
fn ac44_a_caller_outside_every_tab_of_this_daemon_is_refused() {
    let w = world();
    // This process is a session Claude's registry knows, as a session outside Muya or in another daemon's tab is.
    for name in ["model_provider_propose", "model_provider_list"] {
        let args = if name == "model_provider_list" { json!({}) } else { draft("Example proxy", &remote()) };
        let (said, failed) = w.d.tool(name, args);
        assert!(failed && said.starts_with("UNVERIFIED_CALLER"), "{said}");
    }
    // A tab in which no agent is known.
    let shell = w.tab("plain", None);
    assert!(error_of(&shell.propose(draft("Example proxy", &remote()))).starts_with("UNVERIFIED_CALLER"));
    assert!(error_of(&shell.op("model_provider_list", json!({}))).starts_with("UNVERIFIED_CALLER"));
    assert!(w.stored().is_empty() && w.proposed_events().is_empty());
}

fn every_file(dir: &Path, all: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => every_file(&e.path(), all),
            Ok(t) if t.is_file() => all.push(e.path()),
            _ => {}
        }
    }
}

#[test]
fn ac45_a_key_in_any_argument_is_refused_and_kept_nowhere() {
    let w = world();
    let tab = w.tab("sess-A", Some("a"));
    let starts = ["sk-", "sk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "AKIA", "ASIA", "AIza", "hf_", "Bearer ", "Basic ", "-----BEGIN"];
    let mut keys: Vec<String> = starts.iter().map(|p| format!("{p}{MARK}")).collect();
    keys.push(format!("eyJ{MARK}.{MARK}.{MARK}"));
    let base = || draft("Example proxy", &remote());
    let refused = |args: Value, what: &str| {
        let answer = tab.propose(args);
        let e = error_of(&answer);
        assert!(e.contains("Never send a key"), "{what}: {e}");
        assert!(!answer.to_string().contains(MARK), "{what}: the value is repeated");
    };
    for key in &keys {
        for field in ["name", "api", "url", "auth", "note", "models", "headerNames"] {
            let value = match field {
                "models" => json!([{ "id": key }]),
                "headerNames" => json!([key]),
                _ => json!(key),
            };
            refused(with(base(), json!({ field: value })), field);
        }
    }
    let key = &keys[0];
    for (what, args) in [
        ("after a space", with(base(), json!({"note": format!("use {key} here")}))),
        ("padded", with(base(), json!({"name": format!("  {key}")}))),
        ("split by a hidden character", with(base(), json!({"name": format!("s\u{200b}{}", &key[1..])}))),
        ("query", with(base(), json!({"url": format!("{}?v={key}", remote())}))),
        ("encoded query", with(base(), json!({"url": format!("{}?v=sk%2D{MARK}", remote())}))),
        ("path", with(base(), json!({"url": format!("{}/{key}", remote())}))),
        ("credential parameter", with(base(), json!({"url": format!("{}?api_key={MARK}", remote())}))),
        ("a limit", with(base(), json!({"models": [{"id": MODEL, "maxTokens": key}]}))),
        ("an argument of its own", with(base(), json!({"extra": key}))),
        ("an argument name", with(base(), json!({ key.as_str(): 1 }))),
        ("a key argument", with(base(), json!({"key": MARK}))),
        ("header values", with(base(), json!({"headers": {"x-team": MARK}}))),
    ] {
        refused(args, what);
    }
    // A header name with its value attached is no name, and is not repeated either.
    let answer = tab.propose(with(base(), json!({"headerNames": [format!("x-team: {MARK}")]})));
    assert!(error_of(&answer).starts_with("BAD_FIELD") && !answer.to_string().contains(MARK), "{answer}");
    // Through the sidecar, direct and by the gateway's run_tool, whose calls are audited.
    for (name, args) in [("model_provider_propose", with(base(), json!({"note": key}))), ("run_tool", json!({"id": "muya.model_provider_propose", "arguments": with(base(), json!({"note": key}))})), ("model_provider_propose", with(base(), json!({ key.as_str(): 1 })))] {
        let (said, failed) = tab.tool(name, args);
        assert!(failed && said.contains("Never send a key") && !said.contains(MARK), "{said}");
    }
    // Typing into a tab writes to the debug log: it shows that the log is on.
    for (tool, args) in [("open_terminal", json!({"name": "logged"})), ("send_terminal", json!({"target": "logged", "command": "true"}))] {
        let (said, failed) = w.d.tool(tool, args);
        assert!(!failed, "{said}");
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(w.stored().is_empty() && w.proposed_events().is_empty());
    let mut files = vec![];
    every_file(w.d.dir.path(), &mut files);
    assert!(["muyad.log", "muya-debug.log"].iter().all(|log| files.iter().any(|f| f.ends_with(log))), "{files:?}");
    for f in files {
        let bytes = std::fs::read(&f).unwrap_or_default();
        assert!(!bytes.windows(MARK.len()).any(|b| b == MARK.as_bytes()), "{}", f.display());
    }
    assert!(!w.events.lock().unwrap().iter().any(|(_, p)| p.to_string().contains(MARK)));
    // Ordinary words that begin alike still pass.
    id_of(&tab.propose(with(draft("Task-runner", &remote()), json!({"note": "A basic reasoning model; risk_free, desk-top, for masks"}))));
}

#[test]
fn ac46_the_two_tools_their_arguments_and_the_list() {
    let w = world();
    w.d.set_up_vault();
    let own = w.d.provider("Operator proxy", "https://operator.example.test/v1", json!({}), json!({"key": KEY}));
    let tab = w.tab("sess-A", Some("a"));
    for (args, field) in [
        (json!({}), "BAD_FIELD"),
        (with(draft("x", &remote()), json!({"enabled": true})), "BAD_FIELD"),
        (with(draft("x", &remote()), json!({"plainHttp": true})), "BAD_FIELD"),
        (with(draft("x", &remote()), json!({"models": [{"id": MODEL, "images": true}]})), "BAD_FIELD"),
        (with(draft("x", &remote()), json!({"models": []})), "BAD_FIELD: \"models\""),
        (draft("x", "ftp://models.example.test"), "BAD_FIELD: \"url\""),
        (draft("x", "https://user:pw@models.example.test/v1"), "BAD_FIELD: \"url\""),
        (draft("x", "http://169.254.169.254/v1"), "BAD_FIELD: \"url\""),
        (draft("\u{200b}", &remote()), "BAD_FIELD: \"name\""),
    ] {
        let e = error_of(&tab.propose(args.clone()));
        assert!(e.starts_with(field), "{args}: {e}");
    }
    assert!(error_of(&tab.op("model_provider_list", json!({"all": true}))).starts_with("BAD_FIELD"));
    let id = id_of(&tab.propose(draft("Example proxy", &remote())));
    let listed = tab.op("model_provider_list", json!({}));
    assert_eq!(listed, json!({"ok": true, "providers": [
        {"models": [format!("{own}/{MODEL}")], "state": "ready"},
        {"models": [format!("{id}/{MODEL}")], "state": "pending"},
    ]}));
    let (said, failed) = tab.tool("model_provider_list", json!({}));
    assert!(!failed && said.contains(&id) && said.contains("pending") && !said.contains("example.test"), "{said}");
    w.d.rpc("vault.lock", json!({})).unwrap();
    assert_eq!(tab.op("model_provider_list", json!({}))["providers"][0]["state"], "locked");
}

/// The page's example of a waiting proposal is what `get` answers.
#[test]
fn ac41_get_with_a_waiting_proposal_equals_the_example() {
    let w = world();
    w.d.set_up_vault();
    let tab = w.tab("sess-A", Some("docs tab"));
    id_of(&tab.propose(with(draft("Example proxy", &remote()), json!({"headerNames": ["x-team"], "note": "The proxy this tab uses"}))));
    let mut got = w.all();
    // Claude's sign-in is the machine's, not part of this example.
    got["claude"] = json!({"signedIn": true, "source": "account", "useUserSignIn": false});
    let p = &mut got["providers"][0];
    (p["id"], p["rev"]) = (json!("muya-example-7f3a91c04b2d"), json!("b1946ac92492d234"));
    (p["createdAt"], p["changedAt"], p["proposedBy"]["at"]) = (json!(1_798_070_400_000u64), json!(1_798_070_400_000u64), json!(1_798_070_400_000u64));
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-rpc/get-pending.json");
    if std::env::var_os("MUYA_WRITE_EXAMPLES").is_some() {
        std::fs::write(&file, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    assert_eq!(got, serde_json::from_slice::<Value>(&std::fs::read(file).unwrap()).unwrap());
}
