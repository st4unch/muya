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
    for m in ["refresh.status", "refresh.now", "refresh.cancel"] {
        assert!(agent.rpc(m, &json!({"uuid": b.uuid}).to_string()).unwrap_err().contains("app-only"), "{m}");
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
