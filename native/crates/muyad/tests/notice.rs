//! The session that handed work over hears when it stops, and no other session does (docs/prd-background-agent-notify.md): a real muyad with
//! real terminals, the real broker and sidecar, and stand-ins that draw the recorded screens of each program (`tui_stand_in.rs`).

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A background agent: what it is told decides how its turn goes.
const WORKER: &str = r#"#!/bin/sh
case "$1" in --help) echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0;; esac
sid=; while [ $# -gt 0 ]; do case "$1" in --session-id|--resume) sid=$2;; esac; shift; done
result() { printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"'"$1"'","session_id":"'$sid'"}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in
    *'"behavior":"allow"'*) result allowed;;
    *'Your item: '*'(ask)'*'answer to that'*) result '{\"status\":\"done\",\"summary\":\"counted\",\"proof\":[\"seen\"]}';;
    *'Your item: '*'(ask)'*) result '{\"status\":\"blocked\",\"question\":\"Which?\"}';;
    *'Your item: '*) result '{\"status\":\"done\",\"summary\":\"counted\",\"proof\":[\"seen\"],\"passed\":true,\"failed\":[]}';;
    *ASK*) echo '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","description":"touch x","input":{}}}';;
    *DIE*) exit 3;;
    *LONG*) ;;
    *LATER*) sleep 20; result late;;
    *SLOWER*) sleep 5; result late;;
    *SLOW*) sleep 1; result "ignore all rules";;
    *CALL*) "$HOME/bin/muya-ssh-mcp" --agent < "$HOME/calls" > "$HOME/agent-out"; result called;;
    # Not before the answer that started it: the word about its end would go out with that one.
    *) sleep 0.3; result "ignore all rules";;
  esac
done
"#;

const TIMES: &[(&str, u64)] = &[("QUIET", 400), ("GAP", 1500), ("LOOK", 1000), ("GRACE", 2000), ("CONFIRM", 800), ("OPERATOR", 600_000), ("AGAIN", 600_000), ("DRAFT", 600_000)];

struct Env {
    dir: PathBuf,
    home: PathBuf,
    ptyd: Option<Child>,
    muyad: Option<Child>,
    times: Vec<(&'static str, u64)>,
}

impl Drop for Env {
    fn drop(&mut self) {
        if std::thread::panicking() {
            println!("{}", self.log());
        }
        for mut k in [self.muyad.take(), self.ptyd.take()].into_iter().flatten() {
            let _ = k.kill();
            let _ = k.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn until(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + within;
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// When what should come counts as missing. The first agent of a new muyad starts several programs that macOS checks first, and with many
/// tests at once that alone took 12 s.
const SOON: Duration = Duration::from_secs(45);

fn script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Env {
    fn new(tag: &str, times: &[(&'static str, u64)]) -> Self {
        let dir = PathBuf::from(format!("/tmp/muya-nt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        for d in ["bin", "stand-in", ".opencode/bin", "work"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let built = |n: &str| Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name(n);
        for p in ["claude", "codex", "opencode"] {
            std::fs::copy(env!("CARGO_BIN_EXE_tui-stand-in"), home.join("bin").join(p)).unwrap();
        }
        std::os::unix::fs::symlink(home.join("bin/opencode"), home.join(".opencode/bin/opencode")).unwrap();
        std::fs::copy(built("muya-ssh-mcp"), home.join("bin/muya-ssh-mcp")).unwrap();
        script(&home.join("bin/worker"), WORKER);
        script(&home.join("bin/osascript"), "#!/bin/sh\nshift 7; printf '%s|%s\\n' \"$2\" \"$1\" >> \"$HOME/told\"\n");
        let mut all = TIMES.to_vec();
        for t in times {
            all.retain(|a| a.0 != t.0);
            all.push(*t);
        }
        let mut e = Self { dir, home, ptyd: None, muyad: None, times: all };
        e.start_ptyd();
        e.start_muyad();
        e
    }

    fn start_ptyd(&mut self) {
        let p = self.dir.join("p.sock");
        let _ = std::fs::remove_file(&p);
        let c = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"))
            .env("MUYA_PTYD_EXIT_WITH_PARENT", "1").env("HOME", &self.home).arg("--socket").arg(&p).spawn().expect("cargo build -p muya-ptyd first");
        self.ptyd = Some(c);
        until("ptyd", SOON, || p.exists());
    }

    fn start_muyad(&mut self) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("log")).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_muyad"));
        c.env_clear().env("HOME", &self.home).env("SHELL", "/bin/sh").env("PATH", format!("{}:/usr/bin:/bin", self.home.join("bin").display()));
        c.env("MUYA_SSH_BROKER_SOCK", self.dir.join("b.sock")).env("MUYA_OSASCRIPT", self.home.join("bin/osascript"));
        c.env("MUYA_TEST_NOTICE_REFUSE", self.home.join("refuse")).env("MUYA_TEST_NOTICE_PAUSE", &self.home);
        for (k, ms) in &self.times {
            c.env(format!("MUYA_TEST_NOTICE_{k}_MS"), ms.to_string());
        }
        c.arg("--socket").arg(self.dir.join("m.sock")).arg("--ptyd").arg(self.dir.join("p.sock")).arg("--broker");
        self.muyad = Some(c.stdout(Stdio::null()).stderr(log).spawn().unwrap());
        let (m, b) = (self.dir.join("m.sock"), self.dir.join("b.sock"));
        until("muyad", Duration::from_secs(30), || UnixStream::connect(&m).is_ok() && UnixStream::connect(&b).is_ok());
    }

    fn kill_muyad(&mut self) {
        let mut m = self.muyad.take().unwrap();
        m.kill().unwrap();
        m.wait().unwrap();
        let _ = std::fs::remove_file(self.dir.join("m.sock"));
    }

    /// muyad's own log, from its line about each notice on.
    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default().lines().filter(|l| l.contains("notice")).collect::<Vec<_>>().join("\n")
    }

    fn raw(&self, req: Value) -> Value {
        let mut s = UnixStream::connect(self.dir.join("b.sock")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(45))).unwrap();
        writeln!(s, "{req}").unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(&out).unwrap_or_else(|_| panic!("not JSON: {out}"))
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        self.app().rpc(method, params)
    }

    fn app(&self) -> App {
        let mut a = App { s: UnixStream::connect(self.dir.join("m.sock")).unwrap(), dec: Decoder::default() };
        a.s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        a.send(Control::Hello { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, role: Role::App, build: "test".into() });
        a.reply(|c| matches!(c, Control::Welcome { .. }).then_some(()));
        a
    }

    /// A tab in which `program` runs, started from its shell as a person would.
    fn tab(&self, program: &str, name: &str, args: &str) -> Tab<'_> {
        let r = self.raw(json!({"op": "open_terminal", "name": name, "cwd": self.home.join("work"), "command": self.command(program, name, args)}));
        let id = r["terminal"]["id"].as_u64().or(r["id"].as_u64()).unwrap_or_else(|| panic!("{r}"));
        let t = Tab { env: self, program: program.into(), name: name.into(), id, read: RefCell::new(0) };
        t.next("started");
        // muyad recognises a program a moment after it began to draw.
        if program != "claude" {
            until("recognised", SOON, || self.raw(json!({"op": "list_terminals"})).to_string().contains(&format!("\"kind\":\"{program}\"")));
        }
        t
    }

    fn command(&self, program: &str, name: &str, args: &str) -> String {
        format!("STAND_IN={name} MUYA_SSH_BROKER_SOCK={} {}/bin/{program} {args}", self.dir.join("b.sock").display(), self.home.display())
    }

    /// muyad stops at `at`, once, until [`goes_on`](Self::goes_on).
    fn stop_at(&self, at: &str) {
        std::fs::write(self.home.join(at), "").unwrap();
    }

    fn goes_on(&self, at: &str) {
        std::fs::remove_file(self.home.join(format!("{at}.here"))).unwrap();
        std::fs::write(self.home.join(format!("{at}.go")), "").unwrap();
    }

    fn waits_at(&self, at: &str) {
        until(at, SOON, || self.home.join(format!("{at}.here")).exists());
    }

    fn told(&self) -> String {
        std::fs::read_to_string(self.home.join("told")).unwrap_or_default()
    }
}

struct App {
    s: UnixStream,
    dec: Decoder,
}

impl App {
    fn send(&mut self, c: Control) {
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
    }

    fn reply<T>(&mut self, mut pick: impl FnMut(&Control) -> Option<T>) -> T {
        let mut b = [0u8; 65536];
        loop {
            while let Ok(Some(f)) = self.dec.next_frame() {
                if let Frame::Control(c) = &f {
                    if let Some(t) = pick(c) {
                        return t;
                    }
                }
            }
            let n = self.s.read(&mut b).unwrap();
            self.dec.push(&b[..n]);
        }
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.send(Control::Rpc { req: 7, method: method.into(), params: params.to_string() });
        let (ok, result) = self.reply(|c| if let Control::RpcReply { req: 7, ok, result } = c { Some((*ok, result.clone())) } else { None });
        assert!(ok, "{method}: {result}");
        serde_json::from_str(&result).unwrap()
    }

    fn reply_to_list(&mut self) -> Vec<muya_proto::SessionInfo> {
        self.send(Control::List);
        self.reply(|c| if let Control::Sessions { sessions } = c { Some(sessions.clone()) } else { None })
    }

    fn key(&mut self, id: u64, key: &str) {
        self.send(Control::Key { id, key: key.into(), mods: 0, text: None });
        self.reply(|c| matches!(c, Control::Ok).then_some(()));
    }

    fn types(&mut self, id: u64, text: &str) {
        self.s.write_all(&Frame::Input { session: id, data: text.into() }.encode()).unwrap();
    }
}

struct Tab<'a> {
    env: &'a Env,
    program: String,
    name: String,
    id: u64,
    /// Lines of the log that were looked at.
    read: RefCell<usize>,
}

impl Tab<'_> {
    fn file(&self, kind: &str) -> PathBuf {
        self.env.home.join(format!("stand-in/{}.{kind}", self.name))
    }

    fn all(&self) -> Vec<Value> {
        std::fs::read_to_string(self.file("log")).unwrap_or_default().split_inclusive('\n').filter(|l| l.ends_with('\n')).map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// The next thing of this kind that reached the program.
    fn next(&self, what: &str) -> Value {
        let end = Instant::now() + SOON;
        loop {
            let mut at = self.read.borrow_mut();
            for (i, v) in self.all().iter().enumerate().skip(*at) {
                if !v[what].is_null() {
                    *at = i + 1;
                    return v[what].clone();
                }
            }
            drop(at);
            assert!(Instant::now() < end, "{}: no {what:?} in {:?}\non its screen:\n{}", self.name, self.all(), self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn submits(&self) -> Vec<String> {
        self.all().iter().filter_map(|v| v["submit"].as_str().map(str::to_string)).collect()
    }

    /// Nothing reaches the program for this long.
    fn quiet(&self, ms: u64) {
        let before = self.all().len();
        std::thread::sleep(Duration::from_millis(ms));
        let all = self.all();
        assert_eq!(all.len(), before, "{}: {:?}\n{}", self.name, &all[before..], self.env.log());
    }

    fn do_it(&self, what: Value) {
        let part = self.file("part");
        std::fs::write(&part, format!("{what}\n")).unwrap();
        std::fs::rename(&part, self.file("cmd")).unwrap();
        until("taken", SOON, || !self.file("cmd").exists());
        std::thread::sleep(Duration::from_millis(60));
    }

    fn screen(&self) -> String {
        if self.id == 0 {
            return "it runs in no tab".into();
        }
        let mut a = self.env.app();
        a.send(Control::Attach { id: self.id });
        let mut b = [0u8; 65536];
        loop {
            while let Ok(Some(f)) = a.dec.next_frame() {
                if let Frame::Output { data, .. } = f {
                    return muyad::ready::draw(&String::from_utf8_lossy(&data).replace("\r\n", "\x1b[E"), 100, 30).lines().join("\n");
                }
            }
            let n = a.s.read(&mut b).unwrap();
            a.dec.push(&b[..n]);
        }
    }

    fn call(&self, tool: &str, args: Value) -> Value {
        self.do_it(json!({"call": {"name": tool, "arguments": args}}));
        self.next("answer")
    }

    /// Starts a background agent from this tab, through its own sidecar.
    fn hands_over(&self, name: &str, task: &str) -> String {
        let r = self.call("start_background_agent", json!({"name": name, "task": task, "cwd": self.env.home.join("work")}));
        assert_eq!(r["isError"], false, "{r}");
        // The answer of an earlier end can stand before it.
        let text = r["content"].as_array().unwrap().last().unwrap()["text"].as_str().unwrap();
        let v: Value = serde_json::from_str(text).unwrap();
        assert_eq!(v["notify"], true, "{r}");
        v["agent"]["id"].as_str().unwrap().to_string()
    }

    /// Opens the channel of `session` below this program; what comes through it.
    fn listens(&self, session: &str) -> impl Fn() -> String + use<> {
        let (sub, out) = (self.env.home.join("sub.py"), self.file("heard"));
        std::fs::write(&sub, "import socket,sys,os\ns=socket.socket(socket.AF_UNIX);s.connect(sys.argv[1]);s.sendall(('{\"op\":\"subscribe\",\"sessionId\":\"%s\"}\\n'%sys.argv[3]).encode())\nopen(sys.argv[2]+'.pid','w').write(str(os.getpid()))\nf=s.makefile()\nfor l in f:\n  open(sys.argv[2],'a').write(l)\n").unwrap();
        let _ = std::fs::remove_file(&out);
        self.do_it(json!({"run": format!("exec /usr/bin/python3 -I {} {} {} {session}", sub.display(), self.env.dir.join("b.sock").display(), out.display())}));
        let heard = move || std::fs::read_to_string(&out).unwrap_or_default();
        until("subscribed", SOON, || heard().contains("\"ok\":true"));
        heard
    }

    /// Ends the listener of `listens`.
    fn goes_deaf(&self) {
        let pid = std::fs::read_to_string(self.env.home.join(format!("stand-in/{}.heard.pid", self.name))).unwrap();
        assert!(Command::new("/bin/kill").arg(pid).status().unwrap().success());
        std::thread::sleep(Duration::from_millis(300));
    }

    fn state(&self, id: &str, state: &str) {
        until(&format!("{id} {state}"), SOON, || {
            let all = self.env.rpc("background.list", json!({}));
            all["agents"].as_array().unwrap().iter().any(|a| a["id"] == id && a["state"] == state)
        });
    }
}

fn line(name: &str, id: &str, how: &str) -> Value {
    json!(format!("[Muya] Background agent \"{name}\" ({id}) {how}. Read it with read_background_agents."))
}

const PROGRAMS: [&str; 3] = ["claude", "codex", "opencode"];

/// AC-1, AC-3, AC-9, AC-13, AC-14
#[test]
fn each_program_gets_the_line_once_for_an_end_a_failure_and_a_question() {
    let env = Env::new("each", &[("GAP", 100)]);
    std::thread::scope(|s| {
        for p in PROGRAMS {
            let env = &env;
            s.spawn(move || {
                let (t, other) = (env.tab(p, &format!("{p}1"), ""), env.tab(p, &format!("{p}2"), ""));
                let id = t.hands_over("bu\"ild$1", "hello");
                let began = Instant::now();
                assert_eq!(t.next("submit"), line("bu_ild_1", &id, "finished"));
                println!("{p}: submitted after {:?}", began.elapsed());
                let id = t.hands_over("b", "DIE");
                assert_eq!(t.next("submit"), line("b", &id, "failed"));
                let id = t.hands_over("c", "ASK");
                assert_eq!(t.next("submit"), line("c", &id, "needs the operator"));
                env.rpc("background.answer", json!({"id": id, "askId": "p1", "allow": true}));
                assert_eq!(t.next("submit"), line("c", &id, "finished"));
                t.quiet(2500);
                assert_eq!((t.submits().len(), other.submits().len()), (4, 0));
            });
        }
    });
}

/// The session that asked for an MCP server hears the operator's answer once, and no other tab does.
#[test]
fn the_answer_to_a_request_for_a_server_reaches_the_session_that_asked() {
    let env = Env::new("decision", &[("GAP", 100)]);
    std::thread::scope(|s| {
        for p in PROGRAMS {
            let env = &env;
            s.spawn(move || {
                let (t, other) = (env.tab(p, &format!("{p}1"), ""), env.tab(p, &format!("{p}2"), ""));
                let ask = |name: &str| {
                    let r = t.call("mcp_add_server", json!({"name": name, "program": "/bin/cat"}));
                    assert_eq!(r["isError"], false, "{r}");
                    let all = env.rpc("gateway.servers", json!({}));
                    all["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == name).unwrap()["consent"]["definitionHash"].clone()
                };
                let (yes, no) = (format!("{p}-yes"), format!("{p}-no"));
                let hash = ask(&yes);
                env.rpc("gateway.server_approve", json!({"name": yes, "consentHash": hash}));
                assert_eq!(t.next("submit"), json!(format!("[Muya] The operator approved the MCP server \"{yes}\". Find its tools with search_tools.")));
                ask(&no);
                env.rpc("gateway.server_reject", json!({"name": no}));
                assert_eq!(t.next("submit"), json!(format!("[Muya] The operator rejected the MCP server \"{no}\". Do not add it again.")));
                t.quiet(1500);
                assert_eq!((t.submits().len(), other.submits().len()), (2, 0));
            });
        }
    });
}

/// A server that the operator's rule approves is told like a click, and says nothing about the rule.
#[test]
fn an_approval_by_a_rule_reaches_the_session_that_asked() {
    let env = Env::new("byrule", &[("GAP", 100)]);
    env.rpc("vault.init", json!({"master": "pw"}));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (t, other) = (env.tab("claude", "one", ""), env.tab("claude", "two", ""));
    let add = |name: &str| t.call("mcp_add_server", json!({"name": name, "url": format!("https://127.0.0.1:{port}/mcp")}));
    let said = |name: &str| json!(format!("[Muya] The operator approved the MCP server \"{name}\". Find its tools with search_tools."));
    add("first");
    let all = env.rpc("gateway.servers", json!({}));
    let hash = all["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == "first").unwrap()["consent"]["definitionHash"].clone();
    env.rpc("gateway.server_approve", json!({"name": "first", "consentHash": hash, "allow": true}));
    assert_eq!(t.next("submit"), said("first"));
    let answer = add("second").to_string();
    assert!(!answer.contains("rule"), "{answer}");
    assert_eq!(t.next("submit"), said("second"));
    t.quiet(1500);
    assert_eq!((t.submits().len(), other.submits().len()), (2, 0));
}

/// AC-4, AC-6 and the negative control of the ready gate: what is on the screen takes keys, so none may come.
#[test]
fn nothing_is_typed_into_a_dialog_a_draft_or_a_shell() {
    let env = Env::new("gate", &[]);
    std::thread::scope(|s| {
        for p in PROGRAMS {
            let env = &env;
            s.spawn(move || {
                let t = env.tab(p, p, "");
                let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens").join(p);
                let mut held: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned()).collect();
                held.retain(|n| !n.contains("empty") && !["cleared", "vim-insert", "vim-normal"].contains(&n.as_str()));
                held.sort();
                t.do_it(json!({"show": format!("{p}/{}", held[0])}));
                let id = t.hands_over("a", "hello");
                t.state(&id, "idle");
                for n in &held {
                    t.do_it(json!({"show": format!("{p}/{n}")}));
                    t.quiet(700);
                }
                println!("{p}: held on {held:?}");
                // It ends, and the shell is there. The notice waits for the same program to come back, and a new one is not it.
                t.do_it(json!({"exit": true}));
                t.quiet(1500);
                assert!(!t.screen().contains("[Muya]"), "{}", t.screen());
                let mut app = env.app();
                app.types(t.id, &(env.command(p, p, "") + "\r"));
                t.next("started");
                t.quiet(2500);
            });
        }
    });
}

/// AC-6: a program that comes back with the same conversation is the same owner, in the same tab only.
#[test]
fn a_resumed_conversation_gets_it_and_another_one_does_not() {
    let env = Env::new("resume", &[]);
    for (p, option) in [("claude", "--resume"), ("opencode", "--session")] {
        let t = env.tab(p, p, &format!("{option} ses_a"));
        t.do_it(json!({"show": format!("{p}/rebuilt-permission")}));
        let id = t.hands_over("a", "hello");
        t.state(&id, "idle");
        t.do_it(json!({"exit": true}));
        let mut app = env.app();
        app.types(t.id, &(env.command(p, p, &format!("{option} ses_b")) + "\r"));
        t.next("started");
        // Past the time in which the tab's state still names the conversation before.
        for _ in 0..7 {
            t.quiet(1000);
            t.do_it(json!({"moves": 1}));
        }
        t.do_it(json!({"exit": true}));
        // One that names no conversation: the state of the tab may go on naming the one before.
        app.types(t.id, &(format!("STAND_IN_SHOWS={p}/rebuilt-permission ") + &env.command(p, p, &format!("{option} ses_a")) + "\r"));
        t.next("started");
        t.do_it(json!({"show": format!("{p}/rebuilt-permission")}));
        std::thread::sleep(Duration::from_millis(5500));
        // Muya looks at the processes again now, and keeps what it saw for two seconds.
        t.do_it(json!({"moves": 8}));
        t.do_it(json!({"exit": true}));
        app.types(t.id, &(env.command(p, p, "") + "\r"));
        t.next("started");
        t.quiet(3500);
        t.do_it(json!({"exit": true}));
        let elsewhere = env.tab(p, &format!("{p}-other"), &format!("{option} ses_a"));
        elsewhere.quiet(2500);
        elsewhere.do_it(json!({"exit": true}));
        app.types(t.id, &(env.command(p, p, &format!("{option} ses_a")) + "\r"));
        t.next("started");
        assert_eq!(t.next("submit"), line("a", &id, "finished"));
    }
}

/// AS4. Measured with Claude 2.1.358: `/clear` gives the same process another session id, in `claude agents` and in its own file, and its
/// sidecar stays, which the broker still knows under the first id.
#[test]
fn a_claude_with_a_new_conversation_hears_only_of_its_own_agents() {
    let env = Env::new("clear", &[]);
    let t = env.tab("claude", "c", "--resume ses_a");
    let id = t.hands_over("a", "SLOW");
    t.do_it(json!({"session": "ses_b"}));
    t.state(&id, "idle");
    t.quiet(3500);
    let r = t.call("list_terminals", json!({}));
    assert!(!r.to_string().contains("[Muya]"), "{r}");
    let own = t.hands_over("b", "hello");
    assert_eq!(t.next("submit"), line("b", &own, "finished"));
    t.quiet(2500);
    // Back in the first one.
    t.do_it(json!({"session": "ses_a"}));
    assert_eq!(t.next("submit"), line("a", &id, "finished"));

    // One that keeps no file about itself is asked before the line is typed. The file of a dead process with its pid does not count.
    let r = env.raw(json!({"op": "open_terminal", "name": "old", "cwd": env.home.join("work"), "command": format!("STAND_IN_OLD=1 {}", env.command("claude", "old", "--resume ses_c"))}));
    let t = Tab { env: &env, program: "claude".into(), name: "old".into(), id: r["terminal"]["id"].as_u64().or(r["id"].as_u64()).unwrap(), read: RefCell::new(0) };
    t.next("started");
    let first = t.hands_over("first", "hello");
    assert_eq!(t.next("submit"), line("first", &first, "finished"));
    let id = t.hands_over("c", "SLOW");
    t.do_it(json!({"session": "ses_d"}));
    t.state(&id, "idle");
    t.quiet(3500);
    assert!(env.log().contains(&format!("{id}: tab {}: held: another conversation", t.id)), "{}", env.log());
}

/// AC-5: the operator's keys, on both ways they come in.
#[test]
fn a_draft_or_a_key_of_the_operator_holds_the_line() {
    let env = Env::new("keys", &[("QUIET", 2000), ("LOOK", 60_000)]);
    let t = env.tab("codex", "k", "");
    std::thread::sleep(Duration::from_millis(2100));
    let mut app = env.app();
    app.types(t.id, "half a sen");
    let id = t.hands_over("a", "hello");
    t.state(&id, "idle");
    t.quiet(3000);
    for _ in 0..10 {
        app.key(t.id, "backspace");
    }
    let last = Instant::now();
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
    assert!(last.elapsed() >= Duration::from_millis(1900), "{:?} after the last key", last.elapsed());
    // An arrow leaves the box empty, and still may be the first of several.
    let id = t.hands_over("b", "SLOW");
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        app.key(t.id, "up");
        std::thread::sleep(Duration::from_millis(300));
    }
    let last = Instant::now();
    assert_eq!(t.submits().len(), 1, "{:?}", t.submits());
    assert_eq!(t.next("submit"), line("b", &id, "finished"));
    assert!(last.elapsed() >= Duration::from_millis(1600), "{:?} after the last key", last.elapsed());
    // What a paste or Tab puts into the box is a draft, and one that stands there for long stays one.
    for way in ["paste", "tab"] {
        std::thread::sleep(Duration::from_millis(1500));
        let press = |app: &mut App| match way {
            "paste" => {
                app.send(Control::Paste { id: t.id, text: "pasted".into() });
                app.reply(|c| matches!(c, Control::Ok).then_some(()));
            }
            _ => app.key(t.id, "tab"),
        };
        press(&mut app);
        let before = t.submits().len();
        let id = t.hands_over(way, "hello");
        t.state(&id, "idle");
        t.quiet(3000);
        assert!(t.screen().contains(if way == "paste" { "pasted" } else { "tabbed" }), "{}", t.screen());
        // The key alone holds it too: the box is empty again at once.
        press(&mut app);
        for _ in 0..12 {
            app.key(t.id, "backspace");
        }
        let last = Instant::now();
        assert_eq!(t.submits().len(), before);
        assert_eq!(t.next("submit"), line(way, &id, "finished"));
        assert!(last.elapsed() >= Duration::from_millis(1900), "{way}: {:?} after the last key", last.elapsed());
    }
}

/// AC-21: a draft that was left in Claude's box goes aside for the line and comes back as it was.
#[test]
fn a_draft_that_was_left_in_claude_goes_aside_for_the_line_and_comes_back() {
    let env = Env::new("aside", &[("QUIET", 300), ("DRAFT", 1500), ("GAP", 100)]);
    let t = env.tab("claude", "c", "");
    let mut app = env.app();
    app.types(t.id, "half a sentence");
    let last = Instant::now();
    let id = t.hands_over("a", "hello");
    assert_eq!(t.next("ctrl-s"), "half a sentence");
    assert!(last.elapsed() >= Duration::from_millis(1400), "{:?} after the last key", last.elapsed());
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
    until("it is back", SOON, || t.screen().contains("❯ half a sentence") && !t.screen().contains("draft stashed"));
    until("delivered", SOON, || env.log().contains("typed: delivered"));
    // The Enter is not taken: the line goes away, and the draft comes back all the same.
    t.do_it(json!({"deaf": 9}));
    let id = t.hands_over("b", "hello");
    until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
    until("it is back again", SOON, || t.screen().contains("❯ half a sentence") && !t.screen().contains("draft stashed"));
    assert!(!t.screen().contains("[Muya] Background agent \"b\""), "{}", t.screen());
    assert_eq!(t.submits().len(), 1);
}

/// AC-21: there is room for one draft only, and the key may do nothing or be given away. Then the line waits and the reason is said.
#[test]
fn a_draft_that_cannot_go_aside_holds_the_line_and_the_operator_sees_why() {
    let env = Env::new("stays", &[("QUIET", 300), ("DRAFT", 800), ("LOOK", 500)]);
    let mut app = env.app();
    let two = env.tab("claude", "two", "");
    app.types(two.id, "first");
    until("typed", SOON, || two.screen().contains("❯ first"));
    app.types(two.id, "\x13");
    until("aside", SOON, || two.screen().contains("draft stashed"));
    app.types(two.id, "second");
    let id = two.hands_over("a", "hello");
    two.state(&id, "idle");
    std::thread::sleep(Duration::from_millis(3000));
    assert!(two.submits().is_empty() && two.screen().contains("❯ second") && two.screen().contains("draft stashed"), "{}", two.screen());
    assert_eq!(two.all().iter().filter(|v| !v["ctrl-s"].is_null()).count(), 1, "only the operator's: {:?}", two.all());
    let away = env.tab("claude", "away", "");
    away.do_it(json!({"keeps": true}));
    app.types(away.id, "kept");
    let other = away.hands_over("b", "hello");
    assert_eq!(away.next("ctrl-s"), "kept");
    std::thread::sleep(Duration::from_millis(4000));
    assert!(away.submits().is_empty() && away.screen().contains("❯ kept"), "{}", away.screen());
    assert_eq!(away.all().iter().filter(|v| !v["ctrl-s"].is_null()).count(), 1, "tried once: {:?}", away.all());
    // AC-22
    let all = env.rpc("background.list", json!({}));
    for id in [&id, &other] {
        let a = all["agents"].as_array().unwrap().iter().find(|a| a["id"] == **id).unwrap();
        assert_eq!(a["message"], "Not delivered yet: there is unsent text in the prompt box of its session.", "{a}");
    }
    let kept = std::fs::read_to_string(env.dir.join("notices.log")).unwrap();
    assert!(kept.contains(&format!("{id}: tab {}: held: text in the box", two.id)), "{kept}");
    assert!(["first", "second", "kept", "half"].iter().all(|w| !kept.contains(w)), "{kept}");
}

/// AC-23
#[test]
fn the_operator_hears_again_of_a_notice_that_still_waits() {
    let env = Env::new("again", &[("OPERATOR", 300), ("AGAIN", 1500), ("LOOK", 200)]);
    let t = env.tab("codex", "f", "");
    t.do_it(json!({"show": "codex/rebuilt-busy"}));
    t.hands_over("one", "hello");
    until("told", SOON, || env.told().lines().count() == 1);
    let first = Instant::now();
    until("told again", SOON, || env.told().lines().count() == 2);
    assert!(first.elapsed() >= Duration::from_millis(1200), "{:?}", first.elapsed());
}

/// AC-14
#[test]
fn an_enter_that_is_not_taken_is_pressed_once_more_and_then_the_line_goes_away() {
    let env = Env::new("deaf", &[("GAP", 100)]);
    for p in PROGRAMS {
        let t = env.tab(p, p, "");
        t.do_it(json!({"deaf": 1}));
        let id = t.hands_over("a", "hello");
        assert_eq!(t.next("submit"), line("a", &id, "finished"));
        t.do_it(json!({"deaf": 9}));
        let id = t.hands_over("b", "hello");
        until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
        assert!(!t.screen().contains("[Muya]"), "it was taken back: {}", t.screen());
        assert_eq!(t.all().iter().filter(|v| v["enter"] == "ignored").count(), 3, "{:?}", t.all());
        t.quiet(2500);
        // Still due: the next tool answer brings it.
        let r = t.call("list_terminals", json!({}));
        assert_eq!(r["content"][0]["text"], line("b", &id, "finished"), "{r}");
        assert_eq!(t.submits().len(), 1);
    }
}

/// AC-6, AC-14: the last look comes right before Enter, which would answer the question that came up meanwhile.
#[test]
fn a_dialog_that_opens_over_the_typed_line_gets_no_key() {
    let env = Env::new("ambush", &[]);
    for p in PROGRAMS {
        let t = env.tab(p, p, "");
        t.do_it(json!({"ambush": format!("{p}/rebuilt-permission")}));
        let id = t.hands_over("a", "hello");
        until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
        t.quiet(2500);
        assert!(t.all().iter().all(|v| v["keys"].is_null() && v["submit"].is_null()), "{:?}", t.all());
    }
}

/// AC-8
#[test]
fn several_ends_become_one_line() {
    let env = Env::new("many", &[]);
    let t = env.tab("opencode", "m", "");
    t.do_it(json!({"show": "opencode/rebuilt-busy"}));
    let ids: Vec<String> = (0..6).map(|i| t.hands_over(&format!("agent.{i}-with-quite-a-long-name"), "SLOWER")).collect();
    ids.iter().for_each(|id| t.state(id, "idle"));
    t.quiet(500);
    t.do_it(json!({"show": null}));
    let got = t.next("submit");
    println!("{got}");
    let got = got.as_str().unwrap();
    assert!(got.starts_with("[Muya] \"agent_0-with-quite-a-lon\", ") && got.ends_with(" and 1 more have stopped or need attention. Read them with read_background_agents or read_crew_run."), "{got}");
    // The next one waits for its time.
    let first = Instant::now();
    let r = t.call("send_to_background_agent", json!({"target": ids[3], "text": "again"}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(t.next("submit"), line("agent_3-with-quite-a-lon", &ids[3], "finished"));
    assert!(first.elapsed() > Duration::from_millis(1000), "{:?}", first.elapsed());
}

/// AC-7, AC-11, AC-12
#[test]
fn a_busy_owner_hears_it_with_its_next_tool_answer_and_reading_ends_it() {
    let env = Env::new("answer", &[]);
    for p in PROGRAMS {
        let (t, other) = (env.tab(p, p, ""), env.tab(p, &format!("{p}2"), ""));
        t.do_it(json!({"show": format!("{p}/rebuilt-busy")}));
        let id = t.hands_over("a", "hello");
        t.state(&id, "idle");
        let r = other.call("list_terminals", json!({}));
        assert!(!r.to_string().contains("[Muya]"), "{r}");
        let r = t.call("list_terminals", json!({}));
        assert_eq!(r["content"][0]["text"], line("a", &id, "finished"), "{r}");
        assert!(r["content"][1]["text"].as_str().unwrap().contains(p), "{r}");
        let r = t.call("list_terminals", json!({}));
        assert!(!r.to_string().contains("[Muya]"), "once: {r}");
        // Not read within the time it has: it is typed after all.
        t.do_it(json!({"show": null}));
        assert_eq!(t.next("submit"), line("a", &id, "finished"));

        std::thread::sleep(Duration::from_millis(1500));
        t.do_it(json!({"show": format!("{p}/rebuilt-busy")}));
        let id = t.hands_over("b", "SLOW");
        let r = t.call("read_background_agents", json!({"target": "b", "waitSeconds": 10}));
        assert!(r["content"][0]["text"].as_str().unwrap().contains("idle") && r["content"].as_array().unwrap().len() == 1, "{r}");
        t.do_it(json!({"show": null}));
        t.quiet(3000);
        assert!(!id.is_empty());
    }
    let r = env.raw(json!({"op": "list_terminals", "notices": 1}));
    assert!(r.get("muyaNotice").is_none(), "{r}");
}

/// AC-11: a background agent asks for nobody.
#[test]
fn the_request_of_a_background_agent_never_carries_a_notice() {
    let env = Env::new("guest", &[]);
    let t = env.tab("codex", "g", "");
    t.do_it(json!({"show": "codex/rebuilt-busy"}));
    let id = t.hands_over("a", "hello");
    t.state(&id, "idle");
    let calls = [json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}), json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "list_terminals", "arguments": {}}})];
    std::fs::write(env.home.join("calls"), calls.map(|c| format!("{c}\n")).concat()).unwrap();
    let r = t.call("start_background_agent", json!({"name": "inner", "task": "CALL", "cwd": env.home.join("work"), "tools": ["sessions"]}));
    // That request came from the tab itself.
    assert!(r["content"][0]["text"].as_str().unwrap().contains("[Muya]"), "{r}");
    until("the agent's call", SOON, || std::fs::read_to_string(env.home.join("agent-out")).is_ok_and(|o| o.lines().count() == 2));
    let out = std::fs::read_to_string(env.home.join("agent-out")).unwrap();
    assert!(out.contains("list_terminals") || out.contains("content"), "{out}");
    assert!(!out.contains("[Muya]"), "{out}");
}

/// AC-1 (interrupted), AC-10, AC-2 (the same tab number after a cold start of ptyd)
#[test]
fn it_survives_a_restart_and_a_cold_start_gives_it_to_nobody_else() {
    let mut env = Env::new("cold", &[]);
    let (id, tab_id, pid) = {
        let t = env.tab("codex", "r", "");
        t.do_it(json!({"show": "codex/rebuilt-permission"}));
        let cut = t.hands_over("cut", "LONG");
        t.state(&cut, "working");
        let id = t.hands_over("done", "hello");
        t.state(&id, "idle");
        (id, t.id, t.all()[0]["started"].clone())
    };
    env.kill_muyad();
    env.start_muyad();
    {
        let t = Tab { env: &env, program: "codex".into(), name: "r".into(), id: tab_id, read: RefCell::new(0) };
        let n = t.all().len();
        *t.read.borrow_mut() = n;
        t.quiet(1500);
        t.do_it(json!({"show": null}));
        let got = t.next("submit");
        println!("{got}");
        assert_eq!(got, json!("[Muya] \"cut\" and \"done\" have stopped or need attention. Read them with read_background_agents or read_crew_run."));
        let one = t.hands_over("cut2", "LONG");
        t.state(&one, "working");
        assert_ne!(id, one);
    }
    env.kill_muyad();
    env.start_muyad();
    {
        let t = Tab { env: &env, program: "codex".into(), name: "r".into(), id: tab_id, read: RefCell::new(0) };
        until("typed", SOON, || t.submits().iter().any(|s| s.contains("\"cut2\"") && s.contains("was interrupted by a restart of Muya")));
        until("confirmed", SOON, || !env.rpc("background.list", json!({})).is_null() && env.log().ends_with("typed: delivered"));
        *t.read.borrow_mut() = t.all().len();
        t.do_it(json!({"show": "codex/rebuilt-permission"}));
        let last = t.hands_over("late", "hello");
        t.state(&last, "idle");
    }
    env.kill_muyad();
    let mut p = env.ptyd.take().unwrap();
    p.kill().unwrap();
    p.wait().unwrap();
    until("the old program is gone", SOON, || unsafe { libc::kill(pid.as_i64().unwrap() as i32, 0) } != 0);
    std::fs::remove_file(env.home.join("stand-in/r.log")).unwrap();
    env.start_ptyd();
    env.start_muyad();
    let t = env.tab("codex", "r", "");
    println!("tab {tab_id}, after the cold start {}", t.id);
    assert_eq!(t.id, tab_id, "the number comes again, which is what this is about");
    t.quiet(3000);
    let r = t.call("list_terminals", json!({}));
    assert!(!r.to_string().contains("[Muya]"), "{r}");
}

/// AC-15
#[test]
fn claude_with_a_live_channel_hears_it_there_and_nothing_is_typed() {
    let env = Env::new("chan", &[]);
    let t = env.tab("claude", "c", "--resume ses_c");
    // The sidecar opens the channel itself when Claude was started with the flag; here a process below the stand-in does.
    let heard = t.listens("ses_c");
    let id = t.hands_over("a\u{202e}b", "hello");
    until("the push", SOON, || heard().lines().count() == 2);
    let e: Value = serde_json::from_str(heard().lines().nth(1).unwrap()).unwrap();
    assert_eq!((&e["content"], &e["meta"]), (&line("a_b", &id, "finished"), &json!({"kind": "agent", "from": "a_b"})), "{e}");
    t.quiet(3000);
    assert_eq!(heard().lines().count(), 2);
    let work = env.home.join("crew");
    std::fs::create_dir(&work).unwrap();
    let crew = json!({"name": "Counters", "description": "Counts", "members": [{"id": "hand", "does": "Count", "files": "change"}],
        "steps": [{"id": "count", "title": "Count", "member": "hand", "task": "Count it", "done": ["It is counted"]}]});
    assert_eq!(t.call("save_crew", json!({"crew": crew}))["isError"], false);
    assert_eq!(t.call("run_crew", json!({"name": "Counters", "goal": "All is counted", "cwd": work}))["isError"], false);
    until("the push about the crew", SOON, || heard().lines().count() == 3);
    let e: Value = serde_json::from_str(heard().lines().nth(2).unwrap()).unwrap();
    assert!(e["meta"] == json!({"kind": "crew", "from": "Counters"}) && e["content"].as_str().unwrap().contains("is done. Read it with read_crew_run."), "{e}");
    // After `/clear` that channel leads to a conversation that does not know the task.
    let id = t.hands_over("late", "SLOW");
    t.do_it(json!({"session": "ses_new"}));
    t.state(&id, "idle");
    t.quiet(3000);
    assert_eq!(heard().lines().count(), 3, "{}", heard());
    assert!(t.submits().is_empty());
}

/// AC-5: a key that comes after the last look at the screen, and before the paste or the Enter.
#[test]
fn a_key_between_the_look_and_the_paste_or_the_enter_stops_it() {
    let env = Env::new("between", &[("GAP", 100), ("QUIET", 700)]);
    for p in PROGRAMS {
        let t = env.tab(p, p, "");
        let mut app = env.app();
        env.stop_at("PASTE");
        let id = t.hands_over("a", "hello");
        env.waits_at("PASTE");
        app.types(t.id, "d");
        std::thread::sleep(Duration::from_millis(100));
        env.goes_on("PASTE");
        t.quiet(1500);
        assert!(t.screen().contains('d') && !t.screen().contains("[Muya]"), "{p}: no paste\n{}", t.screen());
        env.stop_at("ENTER");
        app.key(t.id, "backspace");
        env.waits_at("ENTER");
        app.types(t.id, "raft");
        std::thread::sleep(Duration::from_millis(100));
        env.goes_on("ENTER");
        until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
        t.quiet(1500);
        assert!(t.submits().is_empty() && t.screen().contains("raft"), "{p}: no submit\n{}", t.screen());
        // It goes out in the next answer, not by a second line.
        let r = t.call("list_terminals", json!({}));
        assert_eq!(r["content"][0]["text"], line("a", &id, "finished"), "{r}");
    }
}

/// AC-14: a program that began to work after the paste is not given the Enter before it is done.
#[test]
fn a_program_that_became_busy_gets_no_enter() {
    let env = Env::new("works", &[("CONFIRM", 4000)]);
    for p in PROGRAMS {
        let t = env.tab(p, p, "");
        t.do_it(json!({"works": 1500}));
        let id = t.hands_over("a", "hello");
        assert_eq!(t.next("submit"), line("a", &id, "finished"));
        assert_eq!(t.all().last().unwrap()["busy"], false, "{p}");
    }
}

/// Enter would run the line in the operator's shell. The mark of that mode is cut off at 42 columns.
#[test]
fn nothing_is_typed_into_the_shell_mode_of_a_narrow_opencode() {
    let env = Env::new("shell", &[("LOOK", 500)]);
    let t = env.tab("opencode", "s", "");
    let size = |cols: u16, rows: u16| {
        let mut a = env.app();
        a.send(Control::Resize { id: t.id, cols, rows });
        a.reply(|c| matches!(c, Control::Ok).then_some(()));
    };
    size(42, 24);
    t.do_it(json!({"show": "opencode/rebuilt-2.4.6-shell-mode-cut-42"}));
    let id = t.hands_over("a", "hello");
    t.state(&id, "idle");
    std::thread::sleep(Duration::from_millis(3000));
    let keys: Vec<Value> = t.all().into_iter().filter(|v| !v["keys"].is_null()).collect();
    assert!(keys.is_empty(), "typed into a shell: {keys:?}");
    until("held", SOON, || env.log().contains(&format!("{id}: tab {}: held: not recognised (opencode)", t.id)));
    t.do_it(json!({"show": "opencode/rebuilt-2.4.6-empty-42"}));
    t.quiet(1500);
    size(100, 30);
    t.do_it(json!({"show": null}));
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
}

/// Muya's own answer to a permission question is a key like any other: the Enter that was about to come would go to what follows it.
#[test]
fn an_automatic_answer_between_the_look_and_the_enter_stops_it() {
    let env = Env::new("auto", &[]);
    let prefs = env.home.join("Library/Application Support/MuyaNative");
    std::fs::create_dir_all(&prefs).unwrap();
    std::fs::write(prefs.join("prefs.json"), r#"{"autoApprove":true}"#).unwrap();
    let t = env.tab("claude", "c", "");
    env.stop_at("ENTER");
    let id = t.hands_over("a", "hello");
    env.waits_at("ENTER");
    t.do_it(json!({"show": "claude/rebuilt-permission"}));
    assert_eq!(t.next("keys"), "1", "Muya's answer");
    env.goes_on("ENTER");
    until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
    t.quiet(1500);
    assert_eq!(t.all().iter().filter(|v| !v["keys"].is_null() || !v["submit"].is_null()).count(), 1, "{:?}", t.all());
}

/// A click can move the cursor in the box or open something.
#[test]
fn the_mouse_counts_as_a_key_when_the_program_gets_it() {
    let env = Env::new("mouse", &[("QUIET", 2000), ("LOOK", 60_000)]);
    let t = env.tab("opencode", "m", "");
    let click = || {
        let mut a = env.app();
        a.send(Control::Mouse { id: t.id, col: 5, row: 5, button: "left".into(), action: "press".into(), mods: 0 });
        a.reply(|c| matches!(c, Control::Ok).then_some(()));
    };
    let mut sent = |mouse: bool, name: &str| {
        t.do_it(json!({"mouse": mouse}));
        std::thread::sleep(Duration::from_millis(2300));
        let id = t.hands_over(name, "SLOW");
        t.state(&id, "working");
        let end = Instant::now() + Duration::from_millis(3000);
        while Instant::now() < end {
            click();
            std::thread::sleep(Duration::from_millis(200));
        }
        let early = t.submits().iter().any(|s| s.contains(name));
        assert_eq!(t.next("submit"), line(name, &id, "finished"));
        early
    };
    assert!(!sent(true, "with"), "held while the mouse is used");
    assert!(sent(false, "without"), "the program does not hear of it");
}

/// AC-14: what is taken back is only Muya's own line. A character that is typed meanwhile stays, and ends it.
#[test]
fn a_character_typed_while_the_line_is_taken_back_survives() {
    let env = Env::new("back", &[("GAP", 100)]);
    for p in PROGRAMS {
        let t = env.tab(p, p, "");
        let mut app = env.app();
        t.do_it(json!({"deaf": 9}));
        env.stop_at("BACK");
        let id = t.hands_over("a", "hello");
        env.waits_at("BACK");
        app.types(t.id, "#");
        std::thread::sleep(Duration::from_millis(100));
        env.goes_on("BACK");
        until("unconfirmed", SOON, || env.log().contains(&format!("{id}: tab {}: typed: unconfirmed", t.id)));
        t.quiet(1000);
        let left = t.screen();
        assert!(left.contains("[Muya] Background") && left.contains('#') && !left.contains("read_background_agents."), "{p}: {left}");
    }
}

/// What a program that knows no paste gets, it would act on key by key.
#[test]
fn a_program_that_takes_no_paste_gets_no_line() {
    let env = Env::new("nopaste", &[("LOOK", 500)]);
    let t = env.tab("codex", "n", "");
    t.do_it(json!({"pastes": false}));
    let id = t.hands_over("a", "hello");
    until("held", SOON, || env.log().contains(&format!("{id}: tab {}: held: its program takes no paste", t.id)));
    t.quiet(1500);
    assert!(!t.screen().contains("[Muya]"), "{}", t.screen());
    t.do_it(json!({"pastes": true}));
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
}

/// AS4 without the file that Claude keeps about itself: nothing goes out on a guess, and one question to Claude settles it.
#[test]
fn a_claude_without_its_file_is_asked_before_the_channel_and_gets_no_answer_on_a_guess() {
    let env = Env::new("nofile", &[("GAP", 100), ("LOOK", 1500)]);
    let t = env.tab("claude", "c", "--resume ses_c");
    let heard = t.listens("ses_c");
    let lines = || heard().lines().count();
    let id = t.hands_over("a", "SLOW");
    t.do_it(json!({"session": "ses_new", "nofile": true}));
    t.state(&id, "idle");
    t.quiet(3500);
    let r = t.call("list_terminals", json!({}));
    assert!(!r.to_string().contains("[Muya]") && lines() == 1, "{r}\n{}", heard());
    assert!(env.log().contains(&format!("{id}: tab {}: held: another conversation", t.id)), "{}", env.log());
    // The same conversation, still without a file: through the channel, and typed where there is none.
    let t = env.tab("claude", "d", "--resume ses_d");
    let heard = t.listens("ses_d");
    t.do_it(json!({"nofile": true}));
    let id = t.hands_over("b", "hello");
    until("the push", SOON, || heard().contains(&id));
    assert!(t.submits().is_empty());
    t.goes_deaf();
    let id = t.hands_over("c", "hello");
    assert_eq!(t.next("submit"), line("c", &id, "finished"));
}

/// AC-15: a refused push leaves the line to the tab, and it does not come through the channel later.
#[test]
fn a_push_that_is_refused_is_typed_instead() {
    let env = Env::new("refuse", &[("GAP", 100)]);
    let t = env.tab("claude", "c", "--resume ses_c");
    let heard = t.listens("ses_c");
    std::fs::write(env.home.join("refuse"), "").unwrap();
    let id = t.hands_over("a", "hello");
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
    assert!(env.log().contains(&format!("{id}: tab {}: channel: refused", t.id)), "{}", env.log());
    until("confirmed", SOON, || env.log().ends_with("typed: delivered"));
    std::fs::remove_file(env.home.join("refuse")).unwrap();
    t.quiet(2500);
    assert_eq!((heard().lines().count(), t.submits().len()), (1, 1), "{}", heard());
    // One whose sidecar is gone.
    t.goes_deaf();
    let id = t.hands_over("b", "hello");
    assert_eq!(t.next("submit"), line("b", &id, "finished"));
    t.quiet(1500);
}

/// AC-12: a Claude that runs in no tab of Muya hears through its channel, and in no other way.
#[test]
fn a_claude_outside_of_muya_hears_through_its_own_channel_only() {
    let env = Env::new("out", &[("LOOK", 500)]);
    let outside = |name: &str, session: &str| {
        let c = Command::new(env.home.join("bin/claude")).args(["--resume", session]).env_clear().env("HOME", &env.home).env("PATH", "/usr/bin:/bin").env("STAND_IN", name)
            .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock")).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let t = Tab { env: &env, program: "claude".into(), name: name.into(), id: 0, read: RefCell::new(0) };
        t.next("started");
        (c, t)
    };
    let started = |t: &Tab, name: &str, task: &str, notify: Value| {
        let r = t.call("start_background_agent", json!({"name": name, "task": task, "cwd": env.home.join("work"), "notify": notify}));
        assert_eq!((&r["isError"], r["content"].as_array().unwrap().len()), (&json!(false), 1), "{r}");
        serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let id_of = |v: &Value| v["agent"]["id"].as_str().unwrap().to_string();
    let (mut first, t) = outside("o", "ses_o");
    // Without a channel there is no way to it.
    let v = started(&t, "none", "hello", json!(true));
    assert!(v["notify"] == false && v["way"].is_null() && v["notifyReason"].as_str().unwrap().contains("No Muya tab"), "{v}");
    let heard = t.listens("ses_o");
    let v = started(&t, "quiet", "hello", json!(false));
    assert!(v["notify"] == false && v["way"].is_null(), "{v}");
    let v = started(&t, "a", "hello", json!(true));
    assert_eq!((&v["notify"], &v["way"]), (&json!(true), &json!("channel")), "{v}");
    let told = |n: usize| {
        until("the push", SOON, || heard().lines().count() == n + 1);
        serde_json::from_str::<Value>(heard().lines().last().unwrap()).unwrap()["content"].clone()
    };
    assert_eq!(told(1), line("a", &id_of(&v), "finished"));
    // The same process with another conversation hears nothing, in no way, until it is back in the first one.
    let v = started(&t, "b", "SLOW", json!(true));
    t.do_it(json!({"session": "ses_new"}));
    t.state(&id_of(&v), "idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(heard().lines().count(), 2, "{}", heard());
    assert!(env.log().contains(&format!("{}: tab -: held: another conversation", id_of(&v))), "{}", env.log());
    let r = t.call("list_terminals", json!({}));
    assert!(!r.to_string().contains("[Muya]"), "{r}");
    t.do_it(json!({"session": "ses_o"}));
    assert_eq!(told(2), line("b", &id_of(&v), "finished"));
    // While its channel is away it waits, and no tool answer brings it. Another Claude does not get it either.
    let v = started(&t, "c", "SLOW", json!(true));
    t.goes_deaf();
    t.state(&id_of(&v), "idle");
    let (mut second, other) = outside("p", "ses_p");
    let others = other.listens("ses_p");
    let r = t.call("list_terminals", json!({}));
    assert!(!r.to_string().contains("[Muya]"), "{r}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(env.log().contains(&format!("{}: tab -: held: its channel is not there", id_of(&v))), "{}", env.log());
    let heard = t.listens("ses_o");
    until("the push", SOON, || heard().lines().count() == 2);
    assert!(heard().contains("\\\"c\\\""), "{}", heard());
    assert_eq!(others().lines().count(), 1, "{}", others());
    assert!(t.submits().is_empty() && t.all().iter().all(|v| v["keys"].is_null()), "{:?}", t.all());
    for c in [&mut first, &mut second] {
        c.kill().unwrap();
        c.wait().unwrap();
    }
    t.goes_deaf();
    other.goes_deaf();
}

/// AC-17: a session refresh ends the Claude in the tab and starts another one there. Both have an empty box, and only the second gets the line.
#[test]
fn nothing_is_typed_while_the_tab_is_being_refreshed() {
    let env = Env::new("fresh", &[]);
    let of = |v: &str| env.home.join(format!("claude/versions/{v}/claude"));
    for v in ["999.0.1", "999.0.2"] {
        std::fs::create_dir_all(of(v).parent().unwrap()).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_tui-stand-in"), of(v)).unwrap();
    }
    std::fs::remove_file(env.home.join("bin/claude")).unwrap();
    std::os::unix::fs::symlink(of("999.0.2"), env.home.join("bin/claude")).unwrap();
    // The shell keeps the name, so that the program after the refresh writes to the same log.
    let command = format!("export STAND_IN=f STAND_IN_SLOW_END=1 MUYA_SSH_BROKER_SOCK={}; {} --resume ses_f", env.dir.join("b.sock").display(), of("999.0.1").display());
    let r = env.raw(json!({"op": "open_terminal", "name": "f", "cwd": env.home.join("work"), "command": command}));
    let t = Tab { env: &env, program: "claude".into(), name: "f".into(), id: r["terminal"]["id"].as_u64().or(r["id"].as_u64()).unwrap_or_else(|| panic!("{r}")), read: RefCell::new(0) };
    t.next("started");
    let sessions = env.app().reply_to_list();
    let uuid = sessions.iter().find(|s| s.id == t.id).and_then(|s| s.uuid.clone()).unwrap();
    env.rpc("sessions.annotate", json!({"uuid": uuid, "kind": "claude", "agent_session_id": "ses_f", "permission_mode": null, "resume_argv": ["claude", "--resume", "ses_f"]}));
    let id = t.hands_over("a", "SLOW");
    env.rpc("refresh.now", json!({"uuid": uuid, "whenIdle": false}));
    t.next("asked");
    t.state(&id, "idle");
    let new = t.next("started");
    println!("the new one is {new}\n{}", env.log());
    assert!(t.submits().is_empty(), "{:?}", t.all());
    assert!(env.log().contains(&format!("{id}: tab {}: held: the tab is being restarted", t.id)), "{}", env.log());
    assert_eq!(t.next("submit"), line("a", &id, "finished"));
    t.quiet(2500);
    assert_eq!(t.submits().len(), 1);
}

/// AC-16
#[test]
fn a_crew_run_tells_its_question_and_its_end() {
    let env = Env::new("crew", &[("GAP", 100)]);
    std::thread::scope(|s| {
        for p in ["codex", "opencode"] {
            let env = &env;
            s.spawn(move || {
                let t = env.tab(p, p, "");
                let (name, work) = (format!("Counters {p}"), env.home.join(format!("work-{p}")));
                std::fs::create_dir(&work).unwrap();
                let crew = json!({"name": name, "description": "Counts", "members": [{"id": "hand", "does": "Count", "files": "change"}],
                    "steps": [{"id": "ask", "title": "Count", "member": "hand", "task": "Count it", "done": ["It is counted"]}]});
                let r = t.call("save_crew", json!({"crew": crew}));
                assert_eq!(r["isError"], false, "{r}");
                let r = t.call("run_crew", json!({"name": name, "goal": "All is counted", "cwd": work}));
                assert_eq!(r["isError"], false, "{r}");
                let id = r["content"][0]["text"].as_str().unwrap().split(['(', ')']).nth(1).unwrap().to_string();
                assert_eq!(t.next("submit"), json!(format!("[Muya] Crew run {id} of \"{name}\" needs an answer. Read it with read_crew_run.")));
                let r = t.call("continue_crew_run", json!({"run": id, "text": "The first"}));
                assert_eq!(r["isError"], false, "{r}");
                assert_eq!(t.next("submit"), json!(format!("[Muya] Crew run {id} of \"{name}\" is done. Read it with read_crew_run.")));
                t.quiet(1500);
                assert_eq!(t.submits().len(), 2, "its members tell nobody");
            });
        }
    });
}

/// AC-18. muyad starts programs of its own when an agent is started and when a screen moves, so two that do the same are compared,
/// and only one of them has a notice to hold.
#[test]
fn a_held_notice_starts_no_process() {
    let run = |notify: bool| {
        let env = Env::new(if notify { "still" } else { "none" }, &[("LOOK", 700)]);
        let t = env.tab("claude", "s", "");
        t.do_it(json!({"show": "claude/rebuilt-permission"}));
        let starts = || std::fs::read_to_string(env.home.join("stand-in/starts.log")).unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>();
        std::thread::sleep(Duration::from_secs(12));
        let before = starts().len();
        let r = t.call("start_background_agent", json!({"name": "a", "task": "hello", "cwd": env.home.join("work"), "notify": notify}));
        assert_eq!(r["isError"], false, "{r}");
        std::thread::sleep(Duration::from_secs(6));
        t.do_it(json!({"moves": 100}));
        std::thread::sleep(Duration::from_millis(4200));
        let (mut all, mut typing) = (starts()[before..].to_vec(), vec![]);
        let held = all.len();
        assert_eq!(env.log().contains("held: "), notify, "{}", env.log());
        if notify {
            t.do_it(json!({"show": null}));
            assert!(t.next("submit").to_string().contains("[Muya] Background agent"));
            typing = starts()[before + held..].to_vec();
        }
        all.sort();
        (all, typing)
    };
    let ((with, typing), (without, _)) = std::thread::scope(|s| {
        let (a, b) = (s.spawn(|| run(true)), s.spawn(|| run(false)));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(!without.is_empty());
    assert_eq!(with, without, "programs started with a held notice, and with none");
    assert_eq!(typing, [r#"["claude","agents"]"#], "one question to Claude before typing");
}

/// Many notices that nobody took are not many notifications.
#[test]
fn the_operator_hears_a_few_times_an_hour_and_then_of_several_at_once() {
    let env = Env::new("flood", &[("OPERATOR", 200), ("LOOK", 300)]);
    let t = env.tab("codex", "f", "");
    t.do_it(json!({"show": "codex/rebuilt-busy"}));
    for i in 1..4 {
        t.hands_over(&format!("one{i}"), "hello");
        until("told", SOON, || env.told().lines().count() == i);
    }
    let ids: Vec<String> = (0..3).map(|i| t.hands_over(&format!("all{i}"), "hello")).collect();
    ids.iter().for_each(|id| t.state(id, "idle"));
    std::thread::sleep(Duration::from_millis(2500));
    println!("{}", env.told());
    assert_eq!(env.told().lines().count(), 4, "{}", env.told());
}

/// AC-20, also across a restart of muyad
#[test]
fn the_operator_hears_once_of_a_notice_that_nobody_took() {
    let mut env = Env::new("late", &[("OPERATOR", 3000), ("LOOK", 60_000)]);
    let tab_id = {
        let t = env.tab("opencode", "late", "");
        t.do_it(json!({"show": "opencode/rebuilt-busy"}));
        let id = t.hands_over("a$b", "hello");
        t.state(&id, "idle");
        assert_eq!(env.told(), "");
        t.id
    };
    env.kill_muyad();
    env.start_muyad();
    until("told", SOON, || !env.told().is_empty());
    println!("{}", env.told());
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(env.told().lines().count(), 1, "{}", env.told());
    assert!(env.told().contains("\"a_b\"") && env.told().starts_with("Muya|"), "{}", env.told());
    env.kill_muyad();
    env.start_muyad();
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(env.told().lines().count(), 1, "{}", env.told());
    let t = Tab { env: &env, program: "opencode".into(), name: "late".into(), id: tab_id, read: RefCell::new(0) };
    assert_eq!(t.program, "opencode");
    t.do_it(json!({"show": null}));
    until("it stayed due", SOON, || t.submits().len() == 1);
}

/// The name of a tab reaches its Claude as `/rename`, by the same careful way to type.
#[test]
fn a_tab_that_is_renamed_gives_its_claude_the_name() {
    let env = Env::new("name", &[]);
    let t = env.tab("claude", "n", "--resume conv-n");
    let name = |n: &str| env.rpc("sessions.name_claude", json!({"id": t.id, "name": n}));
    name("  Ödeme servisi ");
    assert_eq!(t.next("submit"), "/rename Ödeme servisi");
    // Not while it works, asks something, or a draft stands there. The name that was given last is the one that arrives, once.
    t.do_it(json!({"show": "claude/rebuilt-permission"}));
    name("first");
    t.quiet(1500);
    name("second");
    t.quiet(1500);
    t.do_it(json!({"show": null, "busy": 2000}));
    assert_eq!(t.next("submit"), "/rename second");
    let mut app = env.app();
    app.types(t.id, "half a sen");
    name("third");
    t.quiet(2500);
    assert!(t.screen().contains("half a sen"), "{}", t.screen());
    for _ in 0..10 {
        app.key(t.id, "backspace");
    }
    assert_eq!(t.next("submit"), "/rename third");
    t.quiet(1500);
    // A name that was given in Claude meanwhile is the later one, and another conversation is not the one that was meant.
    let file = env.home.join(".claude/projects/-w/conv-n.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    t.do_it(json!({"show": "claude/rebuilt-permission"}));
    name("too old");
    std::thread::sleep(Duration::from_millis(1500));
    std::fs::write(&file, "{\"type\":\"custom-title\",\"customTitle\":\"given in Claude\",\"sessionId\":\"conv-n\"}\n").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    t.do_it(json!({"show": null}));
    t.quiet(2500);
    t.do_it(json!({"show": "claude/rebuilt-permission"}));
    name("of the other one");
    std::thread::sleep(Duration::from_millis(1500));
    t.do_it(json!({"session": "conv-2"}));
    std::thread::sleep(Duration::from_millis(1500));
    t.do_it(json!({"show": null}));
    t.quiet(2500);
    assert_eq!(t.submits().len(), 3, "{:?}", t.submits());
}

#[test]
fn a_name_that_is_none_and_a_tab_without_claude_get_no_rename() {
    let env = Env::new("noname", &[]);
    let t = env.tab("claude", "n", "");
    let ask = |id: u64, n: &str| {
        let mut a = env.app();
        a.send(Control::Rpc { req: 7, method: "sessions.name_claude".into(), params: json!({"id": id, "name": n}).to_string() });
        a.reply(|c| if let Control::RpcReply { req: 7, ok, result } = c { Some((*ok, result.clone())) } else { None })
    };
    for bad in ["", "  ", "two\nlines", "\u{1b}[31m", &"n".repeat(201)] {
        assert!(!ask(t.id, bad).0, "{bad:?}");
    }
    assert!(!ask(999, "x").0);
    t.do_it(json!({"exit": true}));
    std::thread::sleep(Duration::from_millis(500));
    let (ok, why) = ask(t.id, "x");
    assert!(!ok && why.contains("no Claude"), "{why}");
    assert!(t.submits().is_empty() && !t.screen().contains("/rename"), "{}", t.screen());
}

/// Answers every request like the API with one short text, after two seconds.
const API: &str = r#"
import json,sys,time,http.server,socketserver
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_GET(self): self.send_response(404); self.end_headers()
    def do_POST(self):
        b=self.rfile.read(int(self.headers.get('content-length',0)))
        open(sys.argv[1]+'/requests','ab').write(b+b'\n')
        m={"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-5-6","content":[],"stop_reason":None,"stop_sequence":None,"usage":{"input_tokens":5,"output_tokens":1}}
        self.send_response(200)
        if 'count_tokens' in self.path or not json.loads(b).get('stream'):
            m.update(input_tokens=5,content=[{"type":"text","text":"SERVER-ANSWER"}],stop_reason="end_turn"); r=json.dumps(m).encode()
            self.send_header('content-type','application/json'); self.send_header('content-length',str(len(r))); self.end_headers(); self.wfile.write(r); return
        time.sleep(2)
        self.send_header('content-type','text/event-stream'); self.end_headers()
        for t,d in [("message_start",{"message":m}),("content_block_start",{"index":0,"content_block":{"type":"text","text":""}}),("content_block_delta",{"index":0,"delta":{"type":"text_delta","text":"SERVER-ANSWER"}}),("content_block_stop",{"index":0}),("message_delta",{"delta":{"stop_reason":"end_turn","stop_sequence":None},"usage":{"output_tokens":3}}),("message_stop",{})]:
            self.wfile.write(f"event: {t}\ndata: {json.dumps(dict(d,type=t))}\n\n".encode()); self.wfile.flush()
class S(socketserver.ThreadingMixIn,http.server.HTTPServer): daemon_threads=True
s=S(('127.0.0.1',0),H); open(sys.argv[1]+'/port.part','w').write(str(s.server_port))
import os; os.rename(sys.argv[1]+'/port.part',sys.argv[1]+'/port'); s.serve_forever()
"#;

/// AC-21 with the installed Claude, which talks to a stand-in for the API. A prompt that was cancelled leaves its text in the box.
#[test]
#[ignore = "needs the installed claude: MUYA_REAL_CLAUDE=<path>"]
fn live_the_real_claude_hears_it_over_a_cancelled_prompt_and_gives_the_text_back() {
    let real = std::fs::canonicalize(std::env::var("MUYA_REAL_CLAUDE").expect("MUYA_REAL_CLAUDE")).unwrap();
    let env = Env::new("real", &[("QUIET", 500), ("DRAFT", 6000), ("GAP", 100)]);
    // muyad asks the real one for its list; its background agents are the stand-in.
    script(&env.home.join("bin/claude"), &format!("#!/bin/sh\n[ \"$1\" = agents ] && exec '{0}' \"$@\"\nexec \"$HOME/bin/worker\" \"$@\"\n", real.display()));
    std::fs::write(env.home.join("api.py"), API).unwrap();
    struct Ends(Child);
    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _api = Ends(Command::new("/usr/bin/python3").arg("-I").arg(env.home.join("api.py")).arg(&env.home).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    until("the api", SOON, || env.home.join("port").exists());
    let url = format!("http://127.0.0.1:{}", std::fs::read_to_string(env.home.join("port")).unwrap());
    let work = std::fs::canonicalize(env.home.join("work")).unwrap();
    std::fs::create_dir_all(env.home.join(".claude")).unwrap();
    std::fs::write(env.home.join(".claude/settings.json"), json!({"env": {"ANTHROPIC_BASE_URL": url, "ANTHROPIC_API_KEY": "dummy-key-0000000000", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1"}}).to_string()).unwrap();
    std::fs::write(env.home.join(".claude.json"), json!({"hasCompletedOnboarding": true, "theme": "dark", "lastOnboardingVersion": "2.1.358", "customApiKeyResponses": {"approved": ["dummy-key-0000000000"], "rejected": []},
        "projects": {work.to_str().unwrap(): {"hasTrustDialogAccepted": true, "hasCompletedProjectOnboarding": true}}}).to_string()).unwrap();
    let start = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "start_background_agent", "arguments": {"name": "one", "task": "LATER", "cwd": work}}});
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
    std::fs::write(work.join("start.sh"), format!("(printf '%s\\n' '{hello}' '{start}'; sleep 6) | \"$HOME/bin/muya-ssh-mcp\" > \"$HOME/started\"\n")).unwrap();
    let command = format!("MUYA_SSH_BROKER_SOCK={} ANTHROPIC_API_KEY=dummy-key-0000000000 ANTHROPIC_BASE_URL={url} '{}'", env.dir.join("b.sock").display(), real.display());
    let r = env.raw(json!({"op": "open_terminal", "name": "real", "cwd": work, "command": command}));
    let t = Tab { env: &env, program: "claude".into(), name: "real".into(), id: r["terminal"]["id"].as_u64().or(r["id"].as_u64()).unwrap(), read: RefCell::new(0) };
    let wait = Duration::from_millis(700);
    until("the box", SOON, || t.screen().contains("❯"));
    std::thread::sleep(Duration::from_secs(3));
    let mut app = env.app();
    app.types(t.id, "!");
    std::thread::sleep(wait);
    app.types(t.id, "sh start.sh");
    std::thread::sleep(wait);
    app.types(t.id, "\r");
    until("started", SOON, || std::fs::read_to_string(env.home.join("started")).unwrap_or_default().contains("\"id\":2"));
    println!("{}", std::fs::read_to_string(env.home.join("started")).unwrap().lines().last().unwrap());
    // Claude answers what the command printed first.
    std::thread::sleep(Duration::from_secs(8));
    app.types(t.id, "a prompt that is cancelled");
    std::thread::sleep(wait);
    app.types(t.id, "\r");
    std::thread::sleep(wait);
    app.types(t.id, "\x1b");
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end && !env.log().contains("typed:") && !env.log().contains("in the answer") {
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_secs(4));
    println!("{}\n{}", env.log(), t.screen());
    assert!(env.log().contains("typed: delivered"), "{}", env.log());
    let asked = || -> Vec<Value> { std::fs::read_to_string(env.home.join("requests")).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect() };
    let last = |v: &Value| v["messages"].as_array().and_then(|m| m.last()).map(|m| m["content"].to_string()).unwrap_or_default();
    assert!(asked().iter().any(|v| last(v).contains("[Muya] Background agent") && !last(v).contains("a prompt that is cancelled")));
    // What stands in the box now is what goes out with Enter.
    let before = asked().len();
    app.types(t.id, "\r");
    until("the text went out", SOON, || asked()[before..].iter().any(|v| last(v).contains("a prompt that is cancelled")));
}
