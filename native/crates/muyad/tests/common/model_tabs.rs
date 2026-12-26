//! Agents in real tabs of a real `muyad`, with its broker and MCP sidecar, for the tests of the provider tools.
#![allow(dead_code)]

use crate::daemon::{self, Daemon, Options};
use crate::rig::{self, wait_until, MODEL, SOON};
use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const HOST: &str = "models.example.test";
/// The tail of every made-up key, which must be found nowhere afterwards.
pub const MARK: &str = "SENTINELpropose0815abcdef";

/// The stand-in `claude`: its session list is a file of the test, and a background run calls Muya's tools on request.
pub const CLAUDE: &str = r#"#!/bin/sh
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

pub fn sidecar() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp")
}

/// A shell in a tab that sends what the test puts beside it, so that its requests come from inside the tab.
pub struct Tab {
    pub at: PathBuf,
    pub n: std::sync::atomic::AtomicU32,
}

impl Tab {
    pub fn run(&self, ext: &str, input: &str) -> String {
        self.send(ext, input);
        self.answer(SOON)
    }

    pub fn send(&self, ext: &str, input: &str) {
        let n = self.n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let tmp = self.at.join("next.tmp");
        std::fs::write(&tmp, input).unwrap();
        std::fs::rename(&tmp, self.at.join(format!("c{n}.{ext}"))).unwrap();
    }

    /// The answer to what was sent last.
    pub fn answer(&self, within: std::time::Duration) -> String {
        let out = self.at.join(format!("c{}.out", self.n.load(std::sync::atomic::Ordering::SeqCst)));
        wait_until("an answer in the tab", within, || out.exists());
        std::fs::read_to_string(out).unwrap()
    }

    pub fn op(&self, op: &str, arguments: Value) -> Value {
        let out = self.run("req", &format!("{}\n", json!({"op": op, "arguments": arguments})));
        serde_json::from_str(out.trim()).unwrap_or_else(|_| panic!("not JSON: {out}"))
    }

    pub fn propose(&self, arguments: Value) -> Value {
        self.op("model_provider_propose", arguments)
    }

    /// A call through the real MCP sidecar: the text and whether it is an error.
    pub fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let out = self.run("mcp", &format!("{call}\n"));
        let v = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["id"] == 1).unwrap_or_else(|| panic!("no reply: {out}"));
        let texts: Vec<&str> = v["result"]["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        (texts.join("\n"), v["result"]["isError"] == true)
    }
}

pub struct World {
    pub d: Daemon,
    pub dns: PathBuf,
    pub events: Arc<Mutex<Vec<(String, Value)>>>,
    pub app: UnixStream,
    pub spawned: std::sync::mpsc::Receiver<u64>,
    pub registry: std::cell::RefCell<Vec<Value>>,
    /// Holds the lookup file of the daemon; removed with the test.
    _names: tempfile::TempDir,
}

pub fn entry(session: &str, pid: i32, name: &str) -> Value {
    json!({"sessionId": session, "pid": pid, "kind": "interactive", "cwd": "/tmp", "name": name, "status": "idle"})
}

pub fn world() -> World {
    world_with(String::new())
}

pub fn world_with(zshenv: String) -> World {
    world_limited(zshenv, "")
}

pub fn world_limited(zshenv: String, limits: &str) -> World {
    world_in(zshenv, limits, vec![])
}

/// `more`: more of the daemon's environment.
pub fn world_in(zshenv: String, limits: &str, more: Vec<(&'static str, String)>) -> World {
    let names = rig::short_dir();
    let dns = rig::dns_file(names.path(), json!({ HOST: ["127.0.0.1"] }));
    let mut d = Daemon::start(Options { env: [vec![("MUYA_TEST_MODEL_DNS", dns.display().to_string()), ("MUYA_TEST_MODEL_LIMITS", limits.into())], more].concat(), zshenv, ..Default::default() });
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
    pub fn write_registry(&self) {
        std::fs::write(self.d.home().join("registry"), Value::Array(self.registry.borrow().clone()).to_string()).unwrap();
    }

    /// A tab whose shell is the Claude session `session`, named `name`; None: a tab no agent is known in.
    pub fn tab(&self, session: &str, name: Option<&str>) -> Tab {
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

    pub fn lookups(&self) -> usize {
        std::fs::read_to_string(format!("{}.log", self.dns.display())).unwrap_or_default().lines().count()
    }

    pub fn all(&self) -> Value {
        self.d.config("get", json!({})).unwrap()
    }

    pub fn providers(&self) -> Vec<Value> {
        self.all()["providers"].as_array().unwrap().clone()
    }

    pub fn proposed_events(&self) -> Vec<Value> {
        self.events.lock().unwrap().iter().filter(|(n, _)| n == "muya://model-provider-proposed").map(|(_, p)| p.clone()).collect()
    }

    pub fn stored(&self) -> Vec<u8> {
        std::fs::read(self.d.state().join("agent-config.json")).unwrap_or_default()
    }

    pub fn audit(&self) -> Vec<Value> {
        let mut rows = vec![];
        for f in std::fs::read_dir(self.d.home().join(".claude/muya-audit")).into_iter().flatten().flatten() {
            rows.extend(std::fs::read_to_string(f.path()).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()));
        }
        rows
    }
}

pub fn draft(name: &str, url: &str) -> Value {
    json!({"name": name, "api": "openai-completions", "url": url, "models": [{"id": MODEL}]})
}

pub fn remote() -> String {
    format!("https://{HOST}/v1")
}

pub fn with(mut v: Value, more: Value) -> Value {
    daemon::merge(&mut v, more);
    v
}

pub fn id_of(answer: &Value) -> String {
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["status"], "pending", "{answer}");
    answer["id"].as_str().unwrap().into()
}

pub fn error_of(answer: &Value) -> String {
    assert_eq!(answer["ok"], false, "{answer}");
    answer["error"].as_str().unwrap().into()
}
