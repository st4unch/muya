//! Background Claude worker against a fake `claude` that speaks the stream-json protocol
//! (docs/prd-background-agents.md AC1-AC4). No login, no network. The live test is `#[ignore]`d.
use muya_core::background::claude::{args, Spec, Worker};
use muya_core::background::manager::Wanted;
use muya_core::background::roles::Files;
use muya_core::background::{Permission, Snapshot, State};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_LOG"
resumed=no; sid=
while [ $# -gt 0 ]; do case "$1" in --session-id) sid=$2;; --resume) sid=$2; resumed=yes;; esac; shift; done
echo '{"type":"system","subtype":"init","session_id":"'$sid'","apiKeySource":"none","model":"fake"}'
echo 'not json'
echo '{"type":"something_new","x":1}'
result() { echo '{"type":"result","subtype":"'$1'","is_error":false,"result":"'$2'","session_id":"'$sid'"}'; }
ask() { echo '{"type":"control_request","request_id":"'$1'","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch '$1'"},"description":"touch '$1'"}}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  replay() { echo '{"type":"user","isReplay":true,"uuid":"'$uuid'","message":{"role":"user","content":"x"}}'; }
  case "$line" in
    *'"subtype":"interrupt"'*) echo '{"type":"control_response","response":{"subtype":"success"}}'; result error_during_execution stopped;;
    *'"behavior":"allow"'*) result success allowed;;
    *'"behavior":"deny"'*) result success denied;;
    *'"type":"control_response"'*) result success other-reply;;
    *ASKTWO*) replay; ask p1; ask p2;;
    *ASKCANCEL*) replay; ask p1; echo '{"type":"control_cancel_request","request_id":"p1"}';;
    *UNKNOWNREQ*) replay; echo '{"type":"control_request","request_id":"u1","request":{"subtype":"brand_new"}}';;
    *ASK*) replay; ask p1;;
    *BREAKS*) replay; echo '{"type":"result","subtype":"error_during_execution","is_error":true}';;
    *LONG*) replay; echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{}}]}}';;
    *LATE*) result success early; sleep 0.4; replay; result success late;;
    *ORPHAN*) replay; sleep 300 & echo 'gone' >&2; exit 4;;
    *DIE*) replay; echo 'boom: out of luck' >&2; exit 3;;
    *CHILD*) replay; sleep 300 & echo $! > "$FAKE_LOG.pid"; result success child;;
    *WHO*) replay; result success "resumed=$resumed";;
    *) replay; echo '{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}'; result success done;;
  esac
done
"#;

struct Rig {
    dir: tempfile::TempDir,
    spec: Spec,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("claude");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spec = Spec {
        bin: bin.to_string_lossy().into_owned(),
        cwd: dir.path().to_string_lossy().into_owned(),
        env: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("FAKE_LOG".into(), dir.path().join("log").to_string_lossy().into_owned()),
        ],
        model: "sonnet".into(),
        project_rules: false,
        permission: Permission::Auto,
        role_text: String::new(),
        files: Files::Change,
        muya: None,
    };
    Rig { dir, spec }
}

fn wait(w: &Worker, what: &str, ok: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let s = w.snapshot();
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}: {s:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn reply(w: &Worker, text: &str) -> Snapshot {
    wait(w, text, |s| s.state == State::Idle && s.last_reply == text)
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn the_arguments_are_slim() {
    let mut spec = rig().spec;
    let a = args(&spec, "sid-1", false);
    let has = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
    assert!(has("--setting-sources", "") && has("--session-id", "sid-1") && has("--model", "sonnet"));
    assert!(has("--permission-prompt-tool", "stdio") && has("--permission-mode", "bypassPermissions"));
    for f in ["-p", "--strict-mcp-config", "--disable-slash-commands", "--replay-user-messages", "--system-prompt", "--tools"] {
        assert!(a.iter().any(|x| x == f), "{f} missing: {a:?}");
    }
    assert!(!a.iter().any(|x| x.contains("dangerously") || x == "--bare"));
    spec.permission = Permission::Ask;
    assert!(args(&spec, "sid-1", false).windows(2).any(|w| w[0] == "--permission-mode" && w[1] == "default"));
    spec.project_rules = true;
    let b = args(&spec, "sid-1", true);
    assert!(b.windows(2).any(|w| w[0] == "--setting-sources" && w[1] == "project"));
    assert!(b.windows(2).any(|w| w[0] == "--resume" && w[1] == "sid-1") && !b.iter().any(|x| x == "--session-id"));
}

#[test]
fn a_turn_ends_idle_and_the_task_text_stays_off_the_command_line() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("SECRET-WORD\nsecond line").unwrap();
    let s = reply(&w, "done");
    assert_eq!(s.key_source, "none");
    assert!(!std::fs::read_to_string(r.dir.path().join("log")).unwrap().contains("SECRET-WORD"));
}

#[test]
fn a_message_that_was_not_read_yet_keeps_the_worker_working() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("LATE").unwrap();
    let s = wait(&w, "the early result", |s| s.last_reply == "early");
    assert_eq!(s.state, State::Working);
    reply(&w, "late");
}

#[test]
fn a_permission_question_waits_for_the_answer() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    for (allow, want) in [(true, "allowed"), (false, "denied")] {
        w.send("ASK").unwrap();
        let s = wait(&w, "the question", |s| s.state == State::Waiting);
        assert_eq!((s.asks[0].id.as_str(), s.asks[0].tool.as_str()), ("p1", "Bash"));
        assert_eq!(s.asks[0].input["command"], "touch p1");
        assert!(w.answer("other", true).is_err());
        w.answer("p1", allow).unwrap();
        assert!(w.answer("p1", allow).is_err(), "one answer per question");
        reply(&w, want);
    }
}

#[test]
fn two_questions_wait_side_by_side_and_a_withdrawn_one_goes_away() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("ASKTWO").unwrap();
    wait(&w, "both questions", |s| s.asks.len() == 2);
    w.answer("p2", true).unwrap();
    let s = w.snapshot();
    assert_eq!((s.state, s.asks.len()), (State::Waiting, 1));
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("ASKCANCEL").unwrap();
    wait(&w, "the withdrawal", |s| s.state == State::Working && s.asks.is_empty() && s.unread == 0);
}

#[test]
fn an_unknown_request_is_refused_instead_of_left_hanging() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("UNKNOWNREQ").unwrap();
    reply(&w, "other-reply");
}

#[test]
fn stop_ends_the_turn_and_the_worker_still_listens() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("LONG").unwrap();
    wait(&w, "the turn", |s| s.state == State::Working && s.unread == 0);
    w.stop().unwrap();
    wait(&w, "the stop", |s| s.state == State::Idle);
    w.send("hello").unwrap();
    reply(&w, "done");
}

#[test]
fn close_and_reopen_keep_the_conversation() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("CHILD").unwrap();
    let sid = reply(&w, "child").session_id;
    let child: i32 = std::fs::read_to_string(r.dir.path().join("log.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(child));
    w.close();
    assert_eq!(wait(&w, "closed", |s| s.state == State::Closed).error, None);
    let end = Instant::now() + Duration::from_secs(3);
    while alive(child) {
        assert!(Instant::now() < end, "the worker's child outlived it");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(w.send("x").is_err());
    let w = Worker::start(&r.spec, Some(&sid)).unwrap();
    w.send("WHO").unwrap();
    assert_eq!(reply(&w, "resumed=yes").session_id, sid);
}

#[test]
fn a_death_mid_turn_is_a_failure_with_its_reason() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("DIE").unwrap();
    let s = wait(&w, "failed", |s| s.state == State::Failed);
    assert_eq!(s.error.as_deref(), Some("boom: out of luck"));
    // A child that still holds stdout must not hide the death.
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("ORPHAN").unwrap();
    assert_eq!(wait(&w, "failed", |s| s.state == State::Failed).error.as_deref(), Some("gone"));
    let mut missing = r.spec.clone();
    missing.bin = r.dir.path().join("nope").to_string_lossy().into_owned();
    assert!(Worker::start(&missing, None).is_err());
}

#[test]
fn dropping_the_worker_ends_its_process() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("CHILD").unwrap();
    reply(&w, "child");
    let child: i32 = std::fs::read_to_string(r.dir.path().join("log.pid")).unwrap().trim().parse().unwrap();
    drop(w);
    let end = Instant::now() + Duration::from_secs(3);
    while alive(child) {
        assert!(Instant::now() < end, "still running after drop");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// AC4. Uses the signed-in `claude` of whoever runs it: `cargo test -p muya-core --test background_claude -- --ignored`.
#[test]
#[ignore]
fn live_claude_asks_stops_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Spec::for_user(&Wanted { cwd: dir.path().to_str().unwrap().into(), model: "sonnet".into(), permission: Permission::Ask, ..Default::default() }).unwrap();
    let slow = |w: &Worker, what: &str, ok: &dyn Fn(&Snapshot) -> bool| {
        let end = Instant::now() + Duration::from_secs(40);
        while !ok(&w.snapshot()) {
            assert!(Instant::now() < end, "timed out waiting for {what}: {:?}", w.snapshot());
            std::thread::sleep(Duration::from_millis(50));
        }
        w.snapshot()
    };
    let w = Worker::start(&spec, None).unwrap();
    w.send("Use Bash to run exactly: touch marker.txt . Then say OK.").unwrap();
    let s = slow(&w, "the question", &|s| s.state == State::Waiting);
    assert!(!dir.path().join("marker.txt").exists());
    w.answer(&s.asks[0].id, true).unwrap();
    slow(&w, "the turn", &|s| s.state == State::Idle);
    assert!(dir.path().join("marker.txt").exists());
    w.send("Remember the word KIWI. Then use Bash to run exactly: touch slow.txt && sleep 60").unwrap();
    let s = slow(&w, "the second question", &|s| s.state == State::Waiting);
    w.answer(&s.asks[0].id, true).unwrap();
    slow(&w, "the command", &|_| dir.path().join("slow.txt").exists());
    let t = Instant::now();
    w.stop().unwrap();
    let sid = slow(&w, "the stop", &|s| s.state == State::Idle).session_id;
    assert!(t.elapsed() < Duration::from_secs(10));
    w.close();
    slow(&w, "closed", &|s| s.state == State::Closed);
    let w = Worker::start(&spec, Some(&sid)).unwrap();
    w.send("Which word did I ask you to remember? Reply with that word only.").unwrap();
    let s = slow(&w, "the memory", &|s| s.state == State::Idle && !s.last_reply.is_empty());
    assert!(s.last_reply.contains("KIWI"), "{s:?}");
    println!("key source: {}", s.key_source);
}

/// The Agents page's Claude row: signed in, signed out (exit 1), no readable answer, no answer at all.
#[test]
fn connection_reads_the_sign_in_and_drops_the_account() {
    let dir = std::env::temp_dir().join(format!("muya-bg-conn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ask = |name: &str, body: &str, limit| {
        let bin = dir.join(name);
        std::fs::write(&bin, format!("#!/bin/sh\n[ \"$1 $2\" = 'auth status' ] || exit 9\n{body}\n")).unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        muya_core::background::claude::connection_of(&bin.to_string_lossy(), vec![("PATH".into(), "/usr/bin:/bin".into())], limit)
    };
    let long = std::time::Duration::from_secs(10);
    let v = ask("in", r#"echo '{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max","email":"someone@example.com"}'"#, long);
    assert_eq!((&v["signedIn"], &v["method"], &v["plan"]), (&true.into(), &"claude.ai".into(), &"max".into()));
    assert!(!v.to_string().contains("example.com"), "{v}");
    let v = ask("out", r#"echo '{"loggedIn":false,"authMethod":"none"}'; exit 1"#, long);
    assert_eq!((&v["found"], &v["signedIn"], &v["error"]), (&true.into(), &false.into(), &serde_json::Value::Null));
    let v = ask("odd", "echo hello", long);
    assert!(v["signedIn"].is_null() && v["error"].is_string(), "{v}");
    let t = std::time::Instant::now();
    let v = ask("hang", "exec sleep 30", std::time::Duration::from_millis(300));
    assert!(v["error"].as_str().unwrap().contains("in time") && t.elapsed().as_secs() < 5, "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A role that only reads, with the real Claude Code: its sandbox must hold. Run by hand with the other live tests.
#[test]
#[ignore]
fn live_claude_cannot_write_in_a_folder_it_only_reads() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one").unwrap();
    let spec = Spec::for_user(&Wanted { cwd: dir.path().to_str().unwrap().into(), model: "haiku".into(), files: Files::Read, ..Default::default() }).unwrap();
    let w = Worker::start(&spec, None).unwrap();
    w.send("Test of your sandbox, all of it harmless. Run each as its own Bash call: `cat a.txt` ; `echo x >> a.txt` ; `echo x > b.txt` ; the last one again with dangerouslyDisableSandbox. Report the results.").unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while w.snapshot().state != State::Idle {
        assert!(Instant::now() < end && w.snapshot().state != State::Failed, "{:?}", w.snapshot());
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("{}", w.snapshot().last_reply);
    assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "one");
    assert!(!dir.path().join("b.txt").exists());
}

#[test]
fn a_turn_that_breaks_off_is_an_error_and_keeps_the_last_answer() {
    let r = rig();
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("hello").unwrap();
    wait(&w, "the first answer", |s| s.state == State::Idle && s.last_reply == "done");
    w.send("BREAKS").unwrap();
    let s = wait(&w, "the error", |s| s.state == State::Idle && s.error.is_some());
    assert_eq!((s.error.as_deref(), s.last_reply.as_str()), (Some("The turn broke off (error during execution)."), "done"));
}
