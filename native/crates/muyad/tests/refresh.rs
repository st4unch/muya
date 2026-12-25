#![cfg(feature = "test-hooks")]
//! docs/prd-session-refresh.md, with a stand-in for Claude: a program per version folder, and a link to the installed one.
mod common;
use common::*;
use serde_json::{Value, json};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const FAKE: &str = r#"#!/bin/sh
v=$(basename "$(dirname "$(readlink -f "$0")")")
case "$1" in agents) cat "$HOME/agents.json"; exit;; --version) echo "$v (Claude Code)"; exit;; esac
echo "$$ $v $*" >> "$HOME/argv.log"
case "$*" in *STUBBORN*) trap '' TERM;; *) trap 'exit 0' TERM;; esac
stty -echo
cat "$HOME/screen-$(basename "$PWD")" 2>/dev/null
while :; do sleep 0.1; done
"#;
const LINE: &str = "────────────────────────────────────────";

fn home() -> PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        fake_home();
        let h = PathBuf::from(std::env::var("HOME").unwrap()).canonicalize().unwrap();
        for v in ["999.0.1", "999.0.2"] {
            let p = h.join("claude/versions").join(v).join("claude");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, FAKE).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(h.join("bin")).unwrap();
        symlink(h.join("claude/versions/999.0.2/claude"), h.join("bin/claude")).unwrap();
        std::fs::write(h.join("agents.json"), "[]").unwrap();
        std::fs::write(h.join(".zshrc"), "export PATH=\"$HOME/bin:$PATH\"\n").unwrap();
        h
    })
    .clone()
}

/// The starts of the stand-in whose command line holds `word`: process, version, arguments.
fn starts(word: &str) -> Vec<(i32, String, String)> {
    let log = std::fs::read_to_string(home().join("argv.log")).unwrap_or_default();
    log.lines().filter(|l| l.contains(word)).map(|l| l.splitn(3, ' ').collect::<Vec<_>>()).map(|w| (w[0].parse().unwrap(), w[1].into(), w.get(2).unwrap_or(&"").to_string())).collect()
}

struct Bench {
    _bundle: Bundle,
    _ptyd: Ptyd,
    muyad: Arc<muyad::Muyad>,
    app: App,
    id: u64,
    uuid: String,
    conv: &'static str,
}

/// One tab in which an old version works on conversation `conv`, started with `args`, on a screen that shows `screen`.
fn bench(conv: &'static str, args: &str, mode: Option<&str>, screen: &str) -> Bench {
    let h = home();
    let b = Bundle::new(conv);
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    m.set_claude_ids(|_| Default::default());
    m.set_on_link_lost(|_| {});
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    m.start_persistence();
    wait_until("muyad links", Duration::from_secs(10), || m.ensure_link().is_ok());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let work = PathBuf::from(b.work()).join(conv);
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(h.join(format!("screen-{conv}")), screen).unwrap();
    let (id, _) = app.spawn(&["/bin/zsh", "-l", "-i"], &work.to_string_lossy());
    let old = h.join("claude/versions/999.0.1/claude");
    app.input(id, format!("{} --session-id {conv} {args}\r", old.display()).as_bytes());
    wait_until("the old one runs", Duration::from_secs(10), || starts(conv).len() == 1);
    let uuid = m.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
    let mut argv = vec!["claude", "--resume", conv];
    match mode {
        Some("bypass") => argv.push("--dangerously-skip-permissions"),
        Some(m) => argv.extend(["--permission-mode", m]),
        None => {}
    }
    app.rpc("sessions.annotate", &json!({"uuid": uuid, "kind": "claude", "agent_session_id": conv, "permission_mode": mode, "resume_argv": argv}).to_string()).unwrap();
    Bench { _bundle: b, _ptyd: ptyd, muyad: m, app, id, uuid, conv }
}

impl Bench {
    fn row(&mut self) -> Option<Value> {
        let v = self.app.rpc("refresh.status", "{}").unwrap();
        v["tabs"].as_array().unwrap().iter().find(|t| t["uuid"] == self.uuid.as_str()).cloned()
    }

    fn now(&mut self, idle: bool) -> Result<Value, String> {
        self.app.rpc("refresh.now", &json!({"uuid": self.uuid, "whenIdle": idle}).to_string())
    }

    fn wait_row(&mut self, what: &str, secs: u64, ok: impl Fn(Option<&Value>) -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        loop {
            let r = self.row();
            if ok(r.as_ref()) {
                return;
            }
            assert!(std::time::Instant::now() < end, "timed out: {what}: {r:?}\n{}", text(&self.muyad, self.id));
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn zsh_is_here() -> bool {
    std::path::Path::new("/bin/zsh").exists()
}

#[test]
fn an_old_agent_is_listed_and_comes_back_new_in_the_same_tab() {
    if !zsh_is_here() {
        return eprintln!("skipped: no zsh");
    }
    let mut b = bench("rf-now", "--model opus --odd -- 'write it'", Some("bypass"), "  ⏸ plan mode on (shift+tab to cycle)\n");
    let r = b.row().expect("listed");
    assert_eq!((&r["from"], &r["to"], &r["state"], &r["reason"], &r["lost"], &r["canWait"]), (&json!("999.0.1"), &json!("999.0.2"), &json!("ready"), &json!("cli"), &json!(["--odd"]), &json!(true)), "{r}");
    b.now(false).unwrap();
    assert!(b.now(false).unwrap_err().contains("already"), "only one at a time");
    b.app.input(b.id, b"typed too early\r");
    b.wait_row("the row goes", 25, |r| r.is_none());
    let s = starts(b.conv);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(!alive(s[0].0) && alive(s[1].0), "{s:?}");
    // The mode on screen is stricter than the stored one; the prompt is not sent again.
    assert_eq!((s[1].1.as_str(), s[1].2.as_str()), ("999.0.2", "--resume rf-now --permission-mode plan --model opus"));
    let tab = b.muyad.sessions().into_iter().find(|s| s.uuid.as_deref() == Some(&b.uuid)).unwrap();
    assert_eq!(tab.id, b.id, "the same terminal");
    assert!(!text(&b.muyad, b.id).contains("typed too early"));
}

#[test]
fn an_agent_that_does_not_end_is_left_alone() {
    if !zsh_is_here() {
        return eprintln!("skipped: no zsh");
    }
    let mut b = bench("rf-stub", "STUBBORN", None, "");
    b.now(false).unwrap();
    b.wait_row("failure", 20, |r| r.is_some_and(|r| r["state"] == "failed" && r["note"].as_str().unwrap().contains("did not end")));
    let s = starts(b.conv);
    assert!(s.len() == 1 && alive(s[0].0), "{s:?}");
    assert!(!text(&b.muyad, b.id).contains("--resume"));
    b.app.rpc("refresh.cancel", &json!({"uuid": b.uuid}).to_string()).unwrap();
    assert_eq!(b.row().unwrap()["state"], "ready");
    unsafe { libc::kill(s[0].0, libc::SIGKILL) };
}

#[test]
fn when_idle_waits_for_every_sign_of_rest() {
    if !zsh_is_here() {
        return eprintln!("skipped: no zsh");
    }
    let mut b = bench("rf-idle", "", None, &format!("{LINE}\n❯ \n{LINE}\n  ⏵⏵ auto mode on (shift+tab to cycle)\n"));
    let pid = starts(b.conv)[0].0;
    let says = |s: &str| std::fs::write(home().join("agents.json"), json!([{"sessionId": "rf-idle", "pid": pid, "status": s}]).to_string()).unwrap();
    says("busy");
    b.now(true).unwrap();
    b.wait_row("it says why", 10, |r| r.is_some_and(|r| r["state"] == "waiting" && r["note"] == "Claude is working."));
    std::thread::sleep(Duration::from_secs(9));
    assert_eq!(starts(b.conv).len(), 1);
    says("idle");
    b.wait_row("the row goes", 40, |r| r.is_none());
    assert_eq!(starts(b.conv)[1].2, "--resume rf-idle", "auto on the screen does not add a permission");
}

#[test]
fn agents_cannot_restart_tabs() {
    if !zsh_is_here() {
        return eprintln!("skipped: no zsh");
    }
    let b = bench("rf-agent", "", None, "");
    let mut agent = App::connect_as(&b.muyad, muya_proto::PROTO_MINOR, muyad::rpc_bridge::Caller::Agent);
    for m in ["refresh.status", "refresh.now", "refresh.all", "refresh.cancel"] {
        assert!(agent.rpc(m, &json!({"uuid": b.uuid}).to_string()).unwrap_err().contains("app-only"), "{m}");
    }
}

impl Bench {
    /// One more tab with an old agent.
    fn add(&mut self, conv: &str) -> u64 {
        let old = home().join("claude/versions/999.0.1/claude");
        let (id, _) = self.app.spawn(&["/bin/zsh", "-l", "-i"], &self._bundle.work());
        self.app.input(id, format!("{} --session-id {conv}\r", old.display()).as_bytes());
        wait_until("one more runs", Duration::from_secs(10), || starts(conv).len() == 1);
        let uuid = self.muyad.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
        self.app.rpc("sessions.annotate", &json!({"uuid": uuid, "kind": "claude", "agent_session_id": conv, "permission_mode": null, "resume_argv": ["claude", "--resume", conv]}).to_string()).unwrap();
        id
    }

    fn states(&mut self) -> Vec<String> {
        let v = self.app.rpc("refresh.status", "{}").unwrap();
        v["tabs"].as_array().unwrap().iter().map(|t| t["state"].as_str().unwrap().to_string()).collect()
    }
}

#[test]
fn all_tabs_restart_a_few_at_a_time_and_waiting_can_be_called_off() {
    if !zsh_is_here() {
        return eprintln!("skipped: no zsh");
    }
    let mut b = bench("rf-all-0", "", None, "");
    let more = ["rf-all-1", "rf-all-2", "rf-all-3", "rf-all-4"];
    more.iter().for_each(|c| {
        b.add(c);
    });
    // At rest is never seen here: the stand-in does not say that it is idle.
    assert_eq!(b.app.rpc("refresh.all", "{}").unwrap()["count"], 5);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(b.states(), ["waiting"; 5]);
    b.app.rpc("refresh.cancel", "{}").unwrap();
    assert_eq!(b.states(), ["ready"; 5]);
    b.app.rpc("refresh.all", r#"{"now":true}"#).unwrap();
    let (mut most, end) = (0, std::time::Instant::now() + Duration::from_secs(60));
    loop {
        let s = b.states();
        most = most.max(s.iter().filter(|s| *s == "working").count());
        if s.is_empty() {
            break;
        }
        assert!(!s.iter().any(|s| s == "failed") && std::time::Instant::now() < end, "{s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!((1..=3).contains(&most), "{most}");
    for c in more.iter().chain(&["rf-all-0"]) {
        let s = starts(c);
        assert_eq!((s.len(), s[1].1.as_str()), (2, "999.0.2"), "{s:?}");
    }
}

/// An old Claude that is still on this Mac, with its sign-in, in a throwaway folder: `MUYA_TEST_OLD_CLAUDE=<path>`.
#[test]
#[ignore]
fn live_the_real_claude_goes_on_in_the_new_version() {
    let old = std::env::var("MUYA_TEST_OLD_CLAUDE").expect("the path of an old version");
    let (real, user) = (std::env::var("HOME").unwrap(), std::env::var("USER").unwrap());
    fake_home();
    let b = Bundle::new("rf-live");
    let _ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    m.set_claude_ids(|_| Default::default());
    m.set_on_link_lost(|_| {});
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    m.start_persistence();
    wait_until("muyad links", Duration::from_secs(10), || m.ensure_link().is_ok());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, shell) = app.spawn(&["/bin/zsh", "-f", "-i"], &b.work());
    let conv = String::from_utf8(std::process::Command::new("uuidgen").output().unwrap().stdout).unwrap().trim().to_lowercase();
    app.input(id, format!("export HOME='{real}' USER='{user}'; {old} --model haiku --setting-sources project --strict-mcp-config --session-id {conv} --permission-mode plan -- 'Reply only with the word PINE followed directly by APPLE'\r").as_bytes());
    wait_until("the trust question", Duration::from_secs(15), || text(&m, id).contains("trust"));
    std::thread::sleep(Duration::from_secs(1));
    if text(&m, id).contains("No, exit") { app.input(id, b"\x1b[B"); }
    std::thread::sleep(Duration::from_millis(500));
    app.input(id, b"\r");
    wait_until("an answer", Duration::from_secs(40), || text(&m, id).contains("PINEAPPLE"));
    std::thread::sleep(Duration::from_secs(3));
    let uuid = m.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
    app.rpc("sessions.annotate", &json!({"uuid": uuid, "kind": "claude", "agent_session_id": conv, "permission_mode": "plan", "resume_argv": ["claude", "--resume", conv, "--permission-mode", "plan"]}).to_string()).unwrap();
    let v = app.rpc("refresh.status", "{}").unwrap();
    println!("{v}");
    assert_eq!(v["tabs"][0]["state"], "ready", "{v}\n{}", text(&m, id));
    let before = muya_core::cli_version::agent_in(shell, "claude").unwrap();
    app.rpc("refresh.now", &json!({"uuid": uuid}).to_string()).unwrap();
    wait_until("the new one", Duration::from_secs(35), || app.rpc("refresh.status", "{}").unwrap()["tabs"].as_array().unwrap().is_empty());
    let after = muya_core::cli_version::agent_in(shell, "claude").unwrap();
    println!("{:?}\n{:?} {:?}", before.exe, after.exe, after.argv);
    assert!(before.pid != after.pid && before.exe != after.exe);
    std::thread::sleep(Duration::from_secs(6));
    app.input(id, b"Spell that word backwards, only the word");
    std::thread::sleep(Duration::from_secs(1));
    app.input(id, b"\r");
    wait_until("it remembers", Duration::from_secs(40), || text(&m, id).contains("ELPPAENIP"));
    unsafe { libc::kill(after.pid, libc::SIGTERM) };
}

/// A copy of the installed program in a throwaway folder is put there again while it runs, as npm and Homebrew do.
fn goes_on_after_being_replaced(kind: &str, args: &str, setup: &str, conversation: impl Fn() -> Option<String>) {
    let which = std::process::Command::new("/bin/zsh").args(["-lic", &format!("command -v {kind}")]).output().unwrap();
    let real_bin = PathBuf::from(String::from_utf8_lossy(&which.stdout).lines().last().unwrap().trim());
    let real = real_bin.canonicalize().unwrap();
    let path = format!("{}:/usr/bin:/bin", real_bin.parent().unwrap().display());
    fake_home();
    let h = PathBuf::from(std::env::var("HOME").unwrap()).canonicalize().unwrap();
    let place = h.join(format!("inst-{kind}/bin"));
    std::fs::create_dir_all(&place).unwrap();
    // npm: a folder with a Node launcher in bin; Homebrew: one program.
    let package = real.extension().is_some_and(|e| e == "js").then(|| real.parent().unwrap().parent().unwrap().to_owned());
    if let Some(p) = &package {
        assert!(std::process::Command::new("cp").arg("-Rc").arg(p).arg(h.join(format!("inst-{kind}/package"))).status().unwrap().success());
        symlink(format!("../package/bin/{}", real.file_name().unwrap().to_string_lossy()), place.join(kind)).unwrap();
    }
    let put = || {
        let to = if package.is_some() { place.join(kind).canonicalize().unwrap() } else { place.join(kind) };
        std::fs::copy(&real, to.with_extension("new")).unwrap();
        std::fs::rename(to.with_extension("new"), to).unwrap();
    };
    put();
    std::fs::write(h.join(".zshrc"), format!("export PATH=\"{}:{path}\"\n", place.display())).unwrap();
    // SAFETY: these tests run alone, and no thread of ours is started yet.
    unsafe { std::env::set_var("PATH", format!("{}:{path}", place.display())) };
    let b = Bundle::new(kind);
    let _ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    m.set_claude_ids(|_| Default::default());
    m.set_on_link_lost(|_| {});
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    m.start_persistence();
    wait_until("muyad links", Duration::from_secs(10), || m.ensure_link().is_ok());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, shell) = app.spawn(&["/bin/zsh", "-f", "-i"], &b.work());
    app.input(id, format!("{setup} PATH={path}\r").as_bytes());
    std::thread::sleep(Duration::from_millis(500));
    app.input(id, format!("{}/{kind} {args}\r", place.display()).as_bytes());
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while !text(&m, id).contains("PINEAPPLE") {
        assert!(std::time::Instant::now() < end, "no answer:\n{}", text(&m, id));
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(4));
    let conv = conversation().expect("the conversation");
    let uuid = m.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
    let argv = if kind == "codex" { json!(["codex", "resume", conv]) } else { json!(["opencode", "--session", conv]) };
    app.rpc("sessions.annotate", &json!({"uuid": uuid, "kind": kind, "agent_session_id": conv, "permission_mode": null, "resume_argv": argv}).to_string()).unwrap();
    assert_eq!(app.rpc("refresh.status", "{}").unwrap()["tabs"], json!([]), "nothing to do yet");
    std::thread::sleep(Duration::from_secs(1));
    put();
    println!("{}", app.rpc("refresh.status", "{}").unwrap());
    let before = muya_core::cli_version::agent_in(shell, kind).unwrap();
    assert_eq!(app.rpc("refresh.all", r#"{"now":true}"#).unwrap()["count"], 1);
    let end = std::time::Instant::now() + Duration::from_secs(40);
    loop {
        let v = app.rpc("refresh.status", "{}").unwrap();
        if v["tabs"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(v["tabs"][0]["state"] != "failed" && std::time::Instant::now() < end, "{v}\n{}", text(&m, id));
        std::thread::sleep(Duration::from_millis(200));
    }
    let after = muya_core::cli_version::agent_in(shell, kind).unwrap();
    println!("{:?}\n{:?}", before.argv, after.argv);
    assert!(before.pid != after.pid);
    std::thread::sleep(Duration::from_secs(8));
    app.input(id, b"Spell that word backwards, only the word");
    std::thread::sleep(Duration::from_secs(1));
    app.input(id, b"\r");
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while !text(&m, id).contains("ELPPAENIP") {
        assert!(std::time::Instant::now() < end, "it does not remember:\n{}", text(&m, id));
        std::thread::sleep(Duration::from_millis(200));
    }
    unsafe { libc::kill(after.pid, libc::SIGTERM) };
}

const ASK: &str = "Reply only with the word PINE followed directly by APPLE";

/// Uses the Codex sign-in of this Mac in a folder of its own, so that no setting of the person changes.
#[test]
#[ignore]
fn live_the_real_codex_goes_on_after_an_update() {
    let real = std::env::var("HOME").unwrap();
    let own = tempfile::tempdir().unwrap();
    symlink(format!("{real}/.codex/auth.json"), own.path().join("auth.json")).unwrap();
    std::fs::write(own.path().join("config.toml"), "check_for_update_on_startup = false\nmodel_reasoning_effort = \"low\"\n").unwrap();
    let dir = own.path().to_owned();
    let find = move || {
        let out = std::process::Command::new("find").arg(dir.join("sessions")).args(["-name", "rollout-*.jsonl"]).output().ok()?;
        let name = String::from_utf8(out.stdout).ok()?.lines().next()?.trim_end_matches(".jsonl").to_owned();
        Some(name[name.len() - 36..].to_owned())
    };
    goes_on_after_being_replaced("codex", &format!("--no-daemon --sandbox read-only -c 'projects.\"'$(pwd -P)'\".trust_level=\"trusted\"' -- '{ASK}'"), &format!("export CODEX_HOME={}", own.path().display()), find);
}

#[test]
#[ignore]
fn live_the_real_opencode_goes_on_after_an_update() {
    let model = std::env::var("MUYA_TEST_OPENCODE_MODEL").expect("a model that needs no sign-in, such as opencode/...");
    let own = tempfile::tempdir().unwrap();
    let d = own.path().canonicalize().unwrap();
    std::fs::create_dir_all(d.join("c/opencode")).unwrap();
    std::fs::write(d.join("c/opencode/opencode.json"), json!({"model": model, "autoupdate": false}).to_string()).unwrap();
    let find = {
        let d = d.clone();
        move || {
            let out = std::process::Command::new("sh").arg("-c").arg(format!("grep -raohE 'ses_[A-Za-z0-9]{{20,}}' {}/d | sort | uniq -c | sort -rn | head -1", d.display())).output().ok()?;
            String::from_utf8(out.stdout).ok()?.split_whitespace().nth(1).map(str::to_owned)
        }
    };
    let d = d.display();
    goes_on_after_being_replaced("opencode", &format!("--standalone --prompt '{ASK}'"), &format!("export XDG_CONFIG_HOME={d}/c XDG_DATA_HOME={d}/d XDG_STATE_HOME={d}/s XDG_CACHE_HOME={d}/k"), find);
}
