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
    world_with(String::new())
}

fn world_with(zshenv: String) -> World {
    world_limited(zshenv, "")
}

fn world_limited(zshenv: String, limits: &str) -> World {
    let names = rig::short_dir();
    let dns = rig::dns_file(names.path(), json!({ HOST: ["127.0.0.1"] }));
    let mut d = Daemon::start(Options { env: vec![("MUYA_TEST_MODEL_DNS", dns.display().to_string()), ("MUYA_TEST_MODEL_LIMITS", limits.into())], zshenv, ..Default::default() });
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
    let tools = ["model_provider_propose", "background_agent_models"];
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
    for name in ["model_provider_propose", "background_agent_models"] {
        let args = if name == "background_agent_models" { json!({}) } else { draft("Example proxy", &remote()) };
        let (said, failed) = w.d.tool(name, args);
        assert!(failed && said.starts_with("UNVERIFIED_CALLER"), "{said}");
    }
    // A tab in which no agent is known.
    let shell = w.tab("plain", None);
    assert!(error_of(&shell.propose(draft("Example proxy", &remote()))).starts_with("UNVERIFIED_CALLER"));
    assert!(error_of(&shell.op("background_agent_models", json!({}))).starts_with("UNVERIFIED_CALLER"));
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
    let w = listing();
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
    assert!(error_of(&tab.op("background_agent_models", json!({"all": true}))).starts_with("BAD_FIELD"));
    let id = id_of(&tab.propose(draft("Example proxy", &remote())));
    let listed = tab.op("background_agent_models", json!({}));
    assert_eq!(listed["providers"], json!([
        {"models": [format!("{own}/{MODEL}")], "state": "ready"},
        {"models": [format!("{id}/{MODEL}")], "state": "pending"},
    ]));
    let (said, failed) = tab.tool("background_agent_models", json!({}));
    assert!(!failed && said.contains(&id) && said.contains("pending") && !said.contains("example.test"), "{said}");
    w.d.rpc("vault.lock", json!({})).unwrap();
    assert_eq!(tab.op("background_agent_models", json!({}))["providers"][0]["state"], "locked");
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

// ---- background_agent_models and the model checks of a start ----------------------------------------------------

/// A `claude` whose list comes as `$HOME/list-mode` says. The account parts are put together here, so that no file
/// holds them as written. A run of `bad-model` ends as Claude Code 2.1.358 ends a refused model.
const LISTING: &str = r#"#!/bin/sh
mode=$(cat "$HOME/list-mode" 2>/dev/null)
case "$1" in
  agents) cat "$HOME/registry" 2>/dev/null || echo '[]'; exit 0;;
  --help) if [ "$mode" = old ]; then echo '--print'; else echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; fi; exit 0;;
esac
# The status look can put `--setting-sources` in front.
who=ACCOUNT
case "$*" in *"auth status"*)
  echo x >> "$HOME/auths"
  if [ "$mode" = signedout ]; then echo '{"loggedIn":false}'; else
    echo '{"loggedIn":true,"authMethod":"claude.ai","email":"'${who}SENTINEL$(cat "$HOME/account" 2>/dev/null)'@example.test","orgId":"'${who}SENTINEL'"}'; fi
  exit 0;; esac
model=; prev=
for a in "$@"; do [ "$prev" = --model ] && model=$a; prev=$a; done
while IFS= read -r line; do
  case "$line" in *'"subtype":"initialize"'*)
    echo $$ >> "$HOME/looks"; pwd > "$HOME/look-cwd"; printf '%s\n' "$@" > "$HOME/look-args"
    case "$mode" in
      slow) exec sleep 60;;
      broken) echo '{"type":"control_response","response":{"subtype":"error","request_id":"muya-models","error":"'${who}SENTINEL'"}}'; exit 1;;
      huge) head -c 2000000 /dev/zero | tr '\0' x; echo;;
      pause) sleep 3;;
    esac
    echo '{"type":"system","subtype":"hook_started"}'
    echo '{"type":"control_response","response":{"subtype":"success","request_id":"muya-models","response":{"account":{"email":"'${who}SENTINEL'@example.test","organization":"'${who}SENTINEL'"},"commands":[{"name":"'${who}SENTINEL'"}],"models":[{"value":"default","resolvedModel":"claude-example-2","displayName":"Default","description":"Use the default","extra":"'${who}SENTINEL'"},{"value":"opus","resolvedModel":"claude-example-2","displayName":"Op\u202eus","description":"Big\u0007 work"},{"value":"bad name","displayName":"dropped"}]}}}';;
  esac
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*)
    echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'
    case "$model" in
      bad-model)
        echo '{"type":"assistant","parent_tool_use_id":null,"error":"model_not_found","is_api_error_message":true,"message":{"model":"<synthetic>","content":[]}}'
        echo '{"type":"result","subtype":"success","is_error":true,"api_error_status":404,"result":"There is an issue with the selected model (bad-model)."}';;
      busy-model)
        echo '{"type":"assistant","parent_tool_use_id":null,"error":"unknown","message":{"content":[]}}'
        echo '{"type":"result","subtype":"success","is_error":true,"api_error_status":400,"result":"API Error: 400"}';;
      *) echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}';;
    esac;;
  esac
done
"#;

/// A Pi that only lists `$HOME/pi-models`.
const PI_LIST: &str = r#"import { appendFileSync, readFileSync } from "node:fs";
process.stdin.on("data", (chunk) => {
  if (!String(chunk).includes("get_available_models")) return;
  appendFileSync(process.env.HOME + "/pi-asked", "x\n");
  const models = JSON.parse(readFileSync(process.env.HOME + "/pi-models", "utf8"));
  let mode = "";
  try { mode = readFileSync(process.env.HOME + "/list-mode", "utf8"); } catch {}
  setTimeout(() => console.log(JSON.stringify({ type: "response", command: "get_available_models", success: true, data: { models } })), mode === "pause" ? 1500 : 0);
});
process.stdin.on("end", () => process.exit(0));
"#;

/// Nothing is kept except Claude's good list, so that a test can change what a stand-in answers.
fn listing() -> World {
    listing_limited("list_status_ms=0,list_failed_ms=0,list_pi_ms=0")
}

fn listing_limited(limits: &str) -> World {
    let w = world_limited(String::new(), limits);
    std::fs::write(w.d.home().join("bin/claude"), LISTING).unwrap();
    std::fs::write(w.d.pi_folder().join("app-1.11.0").join(daemon::BUNDLE).join("cli.js"), PI_LIST).unwrap();
    pi_has(&w, json!([{"provider": "openai", "id": "example-large", "name": "Large\u{202e}"}, {"provider": "muya-x", "id": "own", "name": "own"}]));
    w
}

fn pi_has(w: &World, models: Value) {
    std::fs::write(w.d.home().join("pi-models"), models.to_string()).unwrap();
}

fn mode(w: &World, mode: &str) {
    std::fs::write(w.d.home().join("list-mode"), mode).unwrap();
}

fn lines(w: &World, file: &str) -> usize {
    std::fs::read_to_string(w.d.home().join(file)).unwrap_or_default().lines().count()
}

fn list(tab: &Tab, args: Value) -> Value {
    let v = tab.op("background_agent_models", args);
    assert_eq!(v["ok"], true, "{v}");
    v
}

#[test]
fn the_list_names_each_engines_models_and_nothing_of_the_account() {
    let w = listing();
    w.d.set_up_vault();
    let own = w.d.provider("Operator proxy", "https://operator.example.test/v1", json!({}), json!({"key": KEY}));
    let tab = w.tab("sess-A", Some("a"));
    let all = list(&tab, json!({}));
    assert_eq!(all["claude"], json!({"models": [
        {"model": "default", "name": "Default", "description": "Use the default", "fullId": "claude-example-2", "default": true},
        {"model": "opus", "name": "Opus", "description": "Big work", "fullId": "claude-example-2"},
    ]}));
    assert_eq!(all["pi"], json!({"models": [{"model": "openai/example-large", "name": "Large"}], "default": "Pi's own ChatGPT model: leave `model` out"}));
    assert_eq!(all["providers"], json!([{"models": [format!("{own}/{MODEL}")], "state": "ready"}]));
    // The look itself: no settings, no tools, nowhere near a project.
    assert_eq!(std::fs::read_to_string(w.d.home().join("look-cwd")).unwrap(), "/\n");
    let args = std::fs::read_to_string(w.d.home().join("look-args")).unwrap();
    for part in ["--strict-mcp-config\n", "--setting-sources\n\n", "--tools\n\n"] {
        assert!(args.contains(part), "{args}");
    }
    // A good list is kept.
    assert_eq!(list(&tab, json!({"engine": "claude"})), json!({"ok": true, "claude": all["claude"]}));
    assert_eq!(lines(&w, "looks"), 1);
    let pi = list(&tab, json!({"engine": "pi"}));
    assert!(pi.get("claude").is_none() && pi["pi"] == all["pi"] && pi["providers"] == all["providers"], "{pi}");
    let (said, failed) = tab.tool("background_agent_models", json!({}));
    assert!(!failed && said.contains("openai/example-large") && said.contains("claude-example-2") && !said.contains("example.test"), "{said}");
    for bad in [json!({"all": true}), json!({"engine": "codex"}), json!({"engine": 1}), json!({"engine": "pi", "x": 1})] {
        assert!(error_of(&tab.op("background_agent_models", bad.clone())).starts_with("BAD_FIELD"), "{bad}");
        assert!(tab.tool("background_agent_models", bad).1);
    }

    let mut files = vec![];
    every_file(w.d.dir.path(), &mut files);
    let held: Vec<&PathBuf> = files.iter().filter(|f| String::from_utf8_lossy(&std::fs::read(f).unwrap_or_default()).contains("ACCOUNTSENTINEL")).collect();
    assert!(held.is_empty(), "{held:?}");
    assert!(!(all.to_string() + &said).contains("ACCOUNTSENTINEL"));
}

#[test]
fn an_engine_that_cannot_answer_says_why_and_hides_nothing_else() {
    let w = listing();
    let tab = w.tab("sess-A", Some("a"));
    let why = |m: &str| {
        mode(&w, m);
        let all = list(&tab, json!({}));
        assert_eq!(all["pi"]["models"][0]["model"], "openai/example-large", "{m}: {all}");
        assert!(!all.to_string().contains("ACCOUNTSENTINEL"), "{all}");
        all["claude"]["error"].as_str().unwrap_or_else(|| panic!("{m}: {all}")).to_string()
    };
    let e = why("signedout");
    assert!(e.contains("not signed in"), "{e}");
    assert!(why("old").contains("too old"));
    assert!(why("broken").contains("gave no model list"));
    assert!(why("huge").contains("gave no model list"));
    assert!(why("slow").contains("did not answer in time"));
    let pid: i32 = std::fs::read_to_string(w.d.home().join("looks")).unwrap().lines().last().unwrap().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process is there.
    wait_until("the slow look to be ended and reaped", SOON, || unsafe { libc::kill(pid, 0) } != 0);
    // This world keeps no failure, so the next call looks again.
    mode(&w, "");
    let looked = lines(&w, "looks");
    assert!(list(&tab, json!({}))["claude"]["models"].is_array());
    assert_eq!(lines(&w, "looks"), looked + 1);

    pi_has(&w, json!([]));
    let all = list(&tab, json!({}));
    assert!(all["pi"]["error"].as_str().unwrap().contains("no sign-in or key") && all["claude"]["models"].is_array(), "{all}");
}

#[test]
fn calls_at_the_same_time_share_one_look() {
    let w = listing();
    mode(&w, "pause");
    let tabs = [w.tab("sess-A", Some("a")), w.tab("sess-B", Some("b"))];
    let asked: Vec<_> = tabs.into_iter().map(|tab| std::thread::spawn(move || list(&tab, json!({"engine": "claude"})))).collect();
    let answers: Vec<Value> = asked.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(answers[0]["claude"]["models"].is_array() && answers[0] == answers[1], "{answers:?}");
    assert_eq!(lines(&w, "looks"), 1);
}

/// How often each stand-in was started: sign-in status, Claude's list, Pi's list.
fn starts(w: &World) -> (usize, usize, usize) {
    (lines(w, "auths"), lines(w, "looks"), lines(w, "pi-asked"))
}

#[test]
fn callers_share_the_looks_and_a_good_or_failed_one_is_kept() {
    let w = listing_limited("");
    mode(&w, "pause");
    let tabs = [w.tab("sess-A", Some("a")), w.tab("sess-B", Some("b"))];
    let asked: Vec<_> = tabs.into_iter().map(|tab| std::thread::spawn(move || (list(&tab, json!({})), tab))).collect();
    let tab = asked.into_iter().map(|t| t.join().unwrap().1).last().unwrap();
    assert_eq!(starts(&w), (1, 1, 1), "at the same time");
    for _ in 0..3 {
        assert!(list(&tab, json!({}))["claude"]["models"].is_array());
    }
    assert_eq!(starts(&w), (1, 1, 1), "one after the other");

    // Another sign-in of Pi, then another provider: its list is asked again, Claude's is not.
    let agent = w.d.pi_folder().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(agent.join("auth.json"), r#"{"openai":{"type":"api_key"}}"#).unwrap();
    list(&tab, json!({}));
    list(&tab, json!({}));
    assert_eq!(starts(&w), (1, 1, 2), "after Pi's sign-in changed");
    w.d.provider("Operator proxy", "https://operator.example.test/v1", json!({"auth": "none"}), json!({}));
    list(&tab, json!({}));
    list(&tab, json!({}));
    assert_eq!(starts(&w), (1, 1, 3), "after a provider changed, and only once");

    // An empty Pi list counts as a failure and is kept for a while too.
    pi_has(&w, json!([]));
    std::fs::write(agent.join("auth.json"), "{}").unwrap();
    for _ in 0..3 {
        assert!(list(&tab, json!({"engine": "pi"}))["pi"]["error"].is_string());
    }
    assert_eq!(starts(&w), (1, 1, 4));
}

#[test]
fn a_failed_look_at_claude_is_not_repeated_at_once() {
    let w = listing_limited("");
    mode(&w, "broken");
    let tab = w.tab("sess-A", Some("a"));
    for _ in 0..3 {
        let all = list(&tab, json!({"engine": "claude"}));
        assert!(all["claude"]["error"].as_str().is_some_and(|e| e.contains("no model list")), "{all}");
    }
    assert_eq!(starts(&w), (1, 1, 0));
}

#[test]
fn another_account_gets_its_own_list() {
    let w = listing_limited("list_status_ms=0");
    let tab = w.tab("sess-A", Some("a"));
    list(&tab, json!({"engine": "claude"}));
    list(&tab, json!({"engine": "claude"}));
    assert_eq!(lines(&w, "looks"), 1, "the same account");
    std::fs::write(w.d.home().join("account"), "two").unwrap();
    list(&tab, json!({"engine": "claude"}));
    assert_eq!(lines(&w, "looks"), 2, "another account");
}

/// The answer of `start_background_agent`, which must have started.
fn started(w: &World, name: &str, more: Value) -> Value {
    let mut request = json!({"name": name, "task": "hello", "cwd": w.d.work(), "engine": "claude"});
    daemon::merge(&mut request, more);
    let (said, failed) = w.d.tool("start_background_agent", request);
    assert!(!failed, "{said}");
    w.d.agents().into_iter().find(|a| a["name"] == name).map(|a| json!({"agent": a, "said": said})).unwrap()
}

#[test]
fn a_claude_model_that_is_not_listed_is_started_with_a_note() {
    let w = listing();
    for listed in ["opus", "claude-example-2", "opus[1m]"] {
        let a = started(&w, listed, json!({"model": listed}));
        assert_eq!(a["agent"]["note"], "", "{a}");
        w.d.close(a["agent"]["id"].as_str().unwrap());
    }
    let a = started(&w, "full", json!({"model": "claude-example-9"}));
    let said: Value = serde_json::from_str(a["said"].as_str().unwrap()).unwrap();
    assert!(said["agent"]["note"].as_str().unwrap().starts_with("\"claude-example-9\" is not in Claude Code's model list"), "{a}");
    assert_eq!(a["agent"]["model"], "claude-example-9");
}

#[test]
fn a_start_does_not_wait_for_a_slow_list() {
    let w = listing();
    mode(&w, "slow");
    let timed = |name: &str, ask: Value| {
        let before = std::time::Instant::now();
        let a = started(&w, name, ask);
        (before.elapsed(), a)
    };
    let (plain, _) = timed("plain", json!({}));
    let (named, a) = timed("slow", json!({"model": "claude-example-9"}));
    // The look takes 8 s here; a named model gives it 1 s on top of what any start takes.
    assert!(named < plain + Duration::from_secs(3), "{named:?} after {plain:?}");
    assert_eq!(a["agent"]["note"], "", "{a}");
}

#[test]
fn a_refused_model_shows_as_failed_and_names_the_valid_ones() {
    let w = listing();
    let a = started(&w, "bad", json!({"model": "bad-model"}));
    let id = a["agent"]["id"].as_str().unwrap().to_string();
    wait_until("the refusal", SOON, || ["idle", "failed"].iter().any(|s| w.d.agent(&id)["state"] == *s));
    let now = w.d.agent(&id);
    assert_eq!(now["state"], "failed", "{now}");
    let error = now["error"].as_str().unwrap();
    assert!(error.starts_with("There is an issue with the selected model (bad-model). Valid names include: default, opus."), "{error}");
    assert!(error.contains("background_agent_models") && error.len() < 600, "{error}");

    // Any other error of a turn stays as it was.
    let a = started(&w, "busy", json!({"model": "busy-model"}));
    let id = a["agent"]["id"].as_str().unwrap().to_string();
    wait_until("the turn", SOON, || w.d.agent(&id)["state"] == "idle");
    assert_eq!(w.d.agent(&id)["error"], "API Error: 400");
}

#[test]
fn a_pi_model_without_a_sign_in_is_refused_at_the_start() {
    let w = listing();
    let start = |model: &str| w.d.start_agent("one", "hello", json!({"engine": "pi", "model": model}));
    for model in ["openrouter/example-large", "mythos-example", "openrouter/example-large:high"] {
        let e = start(model).unwrap_err();
        assert!(e.contains("background_agent_models") && e.contains("so the agent was not started"), "{e}");
        let (said, failed) = w.d.tool("start_background_agent", json!({"name": "two", "task": "hello", "cwd": w.d.work(), "engine": "pi", "model": model}));
        assert!(failed && said.contains("background_agent_models"), "{said}");
    }
    assert!(w.d.agents().is_empty());

    // What Pi's own files show is not asked for again.
    let asked = lines(&w, "pi-asked");
    std::fs::create_dir_all(w.d.pi_folder().join("agent")).unwrap();
    std::fs::write(w.d.pi_folder().join("agent/auth.json"), r#"{"openai":{"type":"oauth"}}"#).unwrap();
    std::fs::write(w.d.pi_folder().join("agent/models.json"), json!({"providers": {"fake": {"models": [{"id": "m1"}]}}}).to_string()).unwrap();
    let settled = |name: &str, model: &str| {
        w.d.start_agent(name, "hello", json!({"engine": "pi", "model": model})).unwrap_or_else(|e| panic!("{model}: {e}"));
    };
    for (n, model) in ["openai/example-large", "fake/m1", "m1", "m1:high"].into_iter().enumerate() {
        settled(&format!("known-{n}"), model);
    }
    assert_eq!(lines(&w, "pi-asked"), asked);
    // A bare name of a signed-in provider's model, and a provider whose sign-in only Pi knows of.
    pi_has(&w, json!([{"provider": "example", "id": "only-listed", "name": ""}]));
    settled("bare", "only-listed");
    settled("listed", "example/other");
    assert_eq!(lines(&w, "pi-asked"), asked + 2);
}

/// `cargo test -p muyad --features test-hooks --test model_providers_propose -- --ignored`: the installed `claude`,
/// with a dummy token and nothing that would let it leave this Mac.
#[test]
#[ignore = "needs the installed claude"]
fn the_real_claude_lists_its_models() {
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|p| p.join("claude")).find(|p| p.is_file()).expect("claude on the PATH");
    let zshenv = "export ANTHROPIC_AUTH_TOKEN=dummy-token ANTHROPIC_BASE_URL=http://127.0.0.1:9 HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost\n\
        export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 DISABLE_TELEMETRY=1 DISABLE_ERROR_REPORTING=1\n";
    let w = world_with(zshenv.into());
    let claude = w.d.home().join("bin/claude");
    // Only the session list is the test's, which makes the tab a verified one; all else is the installed claude.
    let wrapper = format!("#!/bin/sh\n[ \"$1\" = agents ] && exec cat \"$HOME/registry\"\nexec '{}' \"$@\"\n", found.display());
    std::fs::write(&claude, wrapper).unwrap();
    let tab = w.tab("sess-A", Some("a"));
    let all = list(&tab, json!({"engine": "claude"}));
    let models = all["claude"]["models"].as_array().unwrap_or_else(|| panic!("{}", all["claude"]["error"]));
    assert!(models.iter().any(|m| m["model"] == "opus" && m["fullId"].as_str().is_some_and(|f| f.starts_with("claude-"))), "{models:?}");
    assert!(models.iter().any(|m| m["default"] == true), "{models:?}");
}
