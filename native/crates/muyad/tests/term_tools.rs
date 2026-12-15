//! docs/prd-native-mcp-terminal.md — `open_terminal`, `send_terminal` and `broadcast` through the real broker
//! socket of a real muyad + ptyd (no fake `claude`: the terminals here are plain shells, so `claude agents`
//! is empty). The "app" is a socket client that attaches to the sessions and reads what the shells print.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    dir: PathBuf,
    kids: Vec<Child>,
    /// Fake sidecar subscription: makes this test process a VERIFIED caller (an unverified peer may not broadcast).
    _sub: Option<UnixStream>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for k in self.kids.iter_mut().rev() {
            let _ = k.kill();
            let _ = k.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// A `claude` whose registry lists one session, `{sid}`, running as this test process. The broker only accepts a
/// session identity the registry and the process ancestry both back, so a test that plays a sidecar needs one.
fn fake_claude_registry(dir: &Path, sid: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let f = bin.join("claude");
    let json = format!(
        r#"{{"pid":{},"cwd":"/tmp","kind":"interactive","startedAt":1,"sessionId":"{sid}","name":"{sid}","status":"idle"}}"#,
        std::process::id()
    );
    // A test may start a second "Claude" inside a tab: it writes that process's pid to `claude-tab.pid`, and the
    // registry then lists it too (the broker pairs a Claude with the tab whose session it runs in).
    let extra = r#"{"pid":'"$(cat claude-tab.pid)"',"cwd":"/tmp","kind":"interactive","startedAt":2,"sessionId":"tab-claude-sess","name":"claude tab","status":"idle"}"#;
    let script = format!(
        "#!/bin/sh\ncd '{}'\nif [ -s claude-tab.pid ]; then echo '[{json},{extra}]'; else echo '[{json}]'; fi\n",
        dir.display()
    );
    std::fs::write(&f, script).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn start(tag: &str) -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-tt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // A short, quiet prompt; nothing else of the machine's shell setup leaks in.
    std::fs::write(home.join(".zshrc"), "PROMPT='%# '\nunsetopt BEEP\n").unwrap();
    let ptyd = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"))
        .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
        .arg("--socket")
        .arg(dir.join("p.sock"))
        .spawn()
        .expect("cargo build --workspace first");
    let mut env = Env {
        dir,
        kids: vec![ptyd],
        _sub: None,
    };
    let p = env.dir.join("p.sock");
    wait_for("ptyd", || p.exists());
    // A stand-in opencode where the daemon looks before the host's install paths: a real one can take 20 s to
    // fail under a throwaway HOME, longer than these tests wait for an answer.
    let opencode_stub = home.join(".opencode/bin/opencode");
    std::fs::create_dir_all(opencode_stub.parent().unwrap()).unwrap();
    std::fs::write(&opencode_stub, "#!/bin/sh\necho '[]'\n").unwrap();
    std::fs::set_permissions(
        &opencode_stub,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", &home)
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin",
                fake_claude_registry(&env.dir, "term-tools-caller").display()
            ),
        )
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .arg("--socket")
        .arg(env.dir.join("m.sock"))
        .arg("--ptyd")
        .arg(&p)
        .arg("--broker")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    env.kids.push(muyad);
    let (m, b) = (env.dir.join("m.sock"), env.dir.join("b.sock"));
    wait_for("muyad + broker sockets", || {
        m.exists() && b.exists() && UnixStream::connect(&b).is_ok()
    });
    let mut sub = UnixStream::connect(&b).unwrap();
    writeln!(
        sub,
        r#"{{"op":"subscribe","sessionId":"term-tools-caller"}}"#
    )
    .unwrap();
    let mut ack = String::new();
    BufReader::new(sub.try_clone().unwrap())
        .read_line(&mut ack)
        .unwrap();
    assert!(ack.contains(r#""ok":true"#), "subscribe: {ack}");
    env._sub = Some(sub);
    env
}

fn broker(env: &Env, req: Value) -> Value {
    let mut s = UnixStream::connect(env.dir.join("b.sock")).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(s, "{req}").unwrap();
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).unwrap();
    serde_json::from_str(&out).unwrap_or_else(|_| panic!("not json: {out}"))
}

/// An attached app: records events and the output of every session it attached to.
struct App {
    s: UnixStream,
    dec: Decoder,
    events: Vec<(String, Value)>,
    out: HashMap<u64, Vec<u8>>,
}

impl App {
    fn connect(sock: &Path) -> Self {
        let s = UnixStream::connect(sock).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut a = Self {
            s,
            dec: Decoder::default(),
            events: vec![],
            out: HashMap::new(),
        };
        a.s.write_all(&Frame::Control(muya_proto::hello(Role::App, "tt-test")).encode())
            .unwrap();
        a.pump_until(|_| false, Duration::from_millis(300)); // the welcome
        a
    }
    fn pump(&mut self) {
        let mut buf = [0u8; 65536];
        if let Ok(n) = self.s.read(&mut buf) {
            assert!(n > 0, "muyad closed");
            self.dec.push(&buf[..n]);
        }
        while let Some(f) = self.dec.next_frame().unwrap() {
            match f {
                Frame::Output { session, data, .. } => {
                    self.out.entry(session).or_default().extend(data)
                }
                Frame::Control(Control::Event { name, payload }) => self
                    .events
                    .push((name, serde_json::from_str(&payload).unwrap())),
                _ => {}
            }
        }
    }
    fn pump_until(&mut self, mut done: impl FnMut(&mut Self) -> bool, within: Duration) -> bool {
        let end = Instant::now() + within;
        loop {
            self.pump();
            if done(self) {
                return true;
            }
            if Instant::now() > end {
                return false;
            }
        }
    }
    fn event(&mut self, name: &str) -> Value {
        assert!(
            self.pump_until(
                |a| a.events.iter().any(|(n, _)| n == name),
                Duration::from_secs(10)
            ),
            "no event {name}: {:?}",
            self.events
        );
        self.events
            .iter()
            .find(|(n, _)| n == name)
            .unwrap()
            .1
            .clone()
    }
    fn attach(&mut self, id: u64) {
        self.s
            .write_all(&Frame::Control(Control::Attach { id }).encode())
            .unwrap();
    }
    fn shows(&mut self, id: u64, needle: &str) -> bool {
        let n = needle.as_bytes().to_vec();
        self.pump_until(
            |a| {
                a.out
                    .get(&id)
                    .is_some_and(|o| o.windows(n.len()).any(|w| w == n.as_slice()))
            },
            Duration::from_secs(15),
        )
    }
}

#[test]
fn open_terminal_send_terminal_and_broadcast_reach_real_shells() {
    let env = start("e2e");
    let mut app = App::connect(&env.dir.join("m.sock"));

    // open_terminal: a shell tab with a name; the app is told to adopt it; the first command runs.
    let r = broker(
        &env,
        json!({"op":"open_terminal","name":"alpha","cwd":"/tmp","command":"echo FIRST$((6*7))"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["name"], "alpha");
    let a = r["id"].as_u64().unwrap();
    let ev = app.event("muya://terminal-opened");
    assert_eq!(
        (ev["id"].as_u64(), ev["name"].as_str(), ev["cwd"].as_str()),
        (Some(a), Some("alpha"), Some("/tmp"))
    );
    app.attach(a);
    assert!(
        app.shows(a, "FIRST42"),
        "the first command ran: {}",
        String::from_utf8_lossy(app.out.get(&a).map_or(&[][..], |v| v))
    );

    // send_terminal: raw text + Enter by name (and by id); the tab shows the output.
    let r = broker(
        &env,
        json!({"op":"send_terminal","target":"alpha","command":"echo HI$((6*7))"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["target"]["id"], a);
    assert!(app.shows(a, "HI42"), "send_terminal output");
    // enter:false types but does not run.
    let r = broker(
        &env,
        json!({"op":"send_terminal","target":a.to_string(),"command":"echo HELD$((6*7))","enter":false}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert!(app.shows(a, "echo HELD$((6*7))"), "typed text is echoed");
    assert!(!app.shows_quick(a, "HELD42"), "not executed without Enter");
    let r = broker(
        &env,
        json!({"op":"send_terminal","target":"alpha","command":"\u{15}echo CTRL"}),
    ); // a control byte in the text is neutralised, not typed as a key
    assert_eq!(r["ok"], true, "{r}");

    // Two more tabs; names must be unique and a missing target is an error.
    let b = broker(&env, json!({"op":"open_terminal","name":"beta"}))["id"]
        .as_u64()
        .unwrap();
    let c = broker(&env, json!({"op":"open_terminal"}));
    assert_eq!(c["name"], "terminal-1", "{c}");
    let c = c["id"].as_u64().unwrap();
    assert_eq!(
        broker(&env, json!({"op":"open_terminal","name":"ALPHA"}))["ok"],
        false
    );
    assert_eq!(
        broker(
            &env,
            json!({"op":"send_terminal","target":"nope","command":"x"})
        )["ok"],
        false
    );
    app.attach(b);
    app.attach(c);

    // broadcast: all three shells run it; one result per target.
    let r = broker(&env, json!({"op":"broadcast","command":"echo BC$((6*7))"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(
        (r["sent"].as_u64(), r["skipped"].as_u64()),
        (Some(3), Some(0)),
        "{r}"
    );
    for id in [a, b, c] {
        assert!(app.shows(id, "BC42"), "broadcast reached {id}");
    }
    assert_eq!(
        r["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["status"] == "sent")
            .count(),
        3
    );
    // kind:"claude" matches nothing here.
    let r = broker(
        &env,
        json!({"op":"broadcast","command":"x","kind":"claude"}),
    );
    assert_eq!(
        (r["ok"].as_bool(), r["sent"].as_u64()),
        (Some(true), Some(0)),
        "{r}"
    );
}

impl App {
    /// Whether `needle` shows up within a short window (for "must NOT appear" checks).
    fn shows_quick(&mut self, id: u64, needle: &str) -> bool {
        let n = needle.as_bytes().to_vec();
        self.pump_until(
            |a| {
                a.out
                    .get(&id)
                    .is_some_and(|o| o.windows(n.len()).any(|w| w == n.as_slice()))
            },
            Duration::from_millis(800),
        )
    }
}

/// A terminal tab whose foreground process is `codex` reports kind "codex" to send_terminal and is NOT a session:
/// send_to_session / read_session / close_session answer with a hint to send_terminal instead of "no running
/// session matches", and list_sessions does not list it. (The fake codex is a symlink to `sleep` named `codex`:
/// Muya recognises the process by its name.)
#[test]
fn a_tab_running_codex_is_a_terminal_not_a_session_and_the_session_tools_say_so() {
    let env = start("hint");
    let r = broker(
        &env,
        json!({"op":"open_terminal","name":"hintcx tab","cwd":"/tmp","command":"ln -s /bin/sleep \"$HOME/codex\" &&\"$HOME/codex\" 300"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let id = r["id"].as_u64().unwrap();
    let mut kind = Value::Null;
    wait_for("the tab to be recognised as codex", || {
        let r = broker(
            &env,
            json!({"op":"send_terminal","target":"hintcx tab","command":"true","enter":false,"includeWaiting":true}),
        );
        kind = r["target"]["kind"].clone();
        kind == "codex"
    });
    // read_session reads a codex tab's terminal screen (it has no Claude transcript).
    for target in ["hintcx tab".to_string(), id.to_string()] {
        let r = broker(&env, json!({"op":"read_session","target":target,"sessionId":"term-tools-caller"}));
        assert!(r["ok"] == true && r["session"]["kind"] == "codex" && r["content"].is_string(), "read_session {target}: {r}");
    }
    for op in ["send_to_session", "close_session", "compact_session", "usage"] {
        for target in ["hintcx tab".to_string(), id.to_string()] {
            let r = broker(
                &env,
                json!({"op":op,"target":target,"text":"hi","deliver":"keys","sessionId":"term-tools-caller"}),
            );
            let e = r["error"].as_str().unwrap_or_default();
            assert!(
                r["ok"] == false && e.contains("terminal tab") && e.contains("send_terminal"),
                "{op} {target}: {r}"
            );
        }
    }
    let r = broker(
        &env,
        json!({"op":"list_sessions","sessionId":"term-tools-caller"}),
    );
    assert!(
        !r.to_string().contains("hintcx"),
        "a codex tab is not a session: {r}"
    );
    let r = broker(
        &env,
        json!({"op":"send_terminal","target":"hintcx tab","command":"x","enter":false}),
    );
    assert_eq!(
        (r["ok"].as_bool(), r["target"]["kind"].as_str()),
        (Some(true), Some("codex")),
        "{r}"
    );
}

/// `list_terminals`: every tab (a shell, an opencode-kind tab, a Claude tab) with its real kind, name, cwd and id;
/// the ids work with `send_terminal` and `read_session shell:<id>`; called from inside one tab, only that tab is
/// `isCurrent`; called from outside every tab, none is; and the answer never carries the pid.
#[test]
fn list_terminals_lists_every_tab_marks_the_callers_own_and_its_ids_work() {
    let env = start("lt");
    let d = env.dir.display().to_string();
    let open = |name: &str, command: &str| {
        let r = broker(&env, json!({"op":"open_terminal","name":name,"cwd":"/tmp","command":command}));
        assert_eq!(r["ok"], true, "{r}");
        r["id"].as_u64().unwrap()
    };
    let shell = open("lt-shell", "echo SHELL-READY");
    let oc = open("lt-oc", "ln -s /bin/sleep \"$HOME/opencode\" && \"$HOME/opencode\" 300");
    let cl = open("lt-claude", &format!("sleep 300 & echo $! > {d}/claude-tab.pid; wait"));
    let rows_of = |r: &Value| r["terminals"].as_array().unwrap_or_else(|| panic!("no terminals: {r}")).clone();
    let mut rows = vec![];
    wait_for("the three tabs to be recognised by kind", || {
        rows = rows_of(&broker(&env, json!({"op":"list_terminals"})));
        // typing without Enter makes the tab's screen re-parse, which is when its agent kind is noticed
        broker(&env, json!({"op":"send_terminal","target":oc.to_string(),"command":"x","enter":false,"includeWaiting":true}));
        let kind = |id: u64| rows.iter().find(|r| r["id"] == id).map(|r| r["kind"].clone());
        kind(shell) == Some(json!("shell")) && kind(oc) == Some(json!("opencode")) && kind(cl) == Some(json!("claude"))
    });
    let row = |id: u64| rows.iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!((row(shell)["name"].clone(), row(shell)["cwd"].clone()), (json!("lt-shell"), json!("/tmp")));
    assert_eq!((row(oc)["name"].clone(), row(oc)["cwd"].clone()), (json!("lt-oc"), json!("/tmp")));
    assert_eq!((row(cl)["name"].clone(), row(cl)["claudeSession"].clone()), (json!("lt-claude"), json!("tab-claude-sess")));
    assert!(rows.iter().all(|r| r["id"].is_u64() && r["isCurrent"] == false && r.get("pid").is_none()), "{rows:?}");

    // the ids work with send_terminal and read_session shell:<id>
    let r = broker(&env, json!({"op":"send_terminal","target":shell.to_string(),"command":"echo VIA-ID$((6*7))"}));
    assert_eq!(r["ok"], true, "{r}");
    let mut read = Value::Null;
    wait_for("read_session shell:<id> to show what send_terminal typed", || {
        read = broker(&env, json!({"op":"read_session","target":format!("shell:{shell}"),"sessionId":"term-tools-caller"}));
        read["content"].as_str().is_some_and(|c| c.contains("VIA-ID42"))
    });
    assert_eq!(read["ok"], true, "{read}");

    // from inside the opencode-kind tab: a child of that tab's shell asks, so only that row is current
    let out = env.dir.join("inside.json");
    let inside = open("lt-inside", &format!("printf '{{\"op\":\"list_terminals\"}}\\n' | nc -U -w 5 {d}/b.sock > {}", out.display()));
    wait_for("the answer written from inside a tab", || std::fs::read_to_string(&out).is_ok_and(|s| s.contains("terminals")));
    let rows = rows_of(&serde_json::from_str(std::fs::read_to_string(&out).unwrap().trim()).unwrap());
    let current: Vec<u64> = rows.iter().filter(|r| r["isCurrent"] == true).map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(current, [inside], "exactly the tab the caller runs in: {rows:?}");
}
