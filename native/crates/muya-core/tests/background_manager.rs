//! Ownership, limits, records and reopening of background agents (docs/prd-background-agents.md section 4), with a
//! fake `claude`.
use muya_core::background::claude::Spec;
use muya_core::background::worker::Engine;
use muya_core::background::Permission;
use muya_core::background::manager::{Config, Manager, StartReq, Who};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
resumed=no; sid=
while [ $# -gt 0 ]; do case "$1" in --session-id) sid=$2;; --resume) sid=$2; resumed=yes;; esac; shift; done
echo $$ >> pids
result() { echo '{"type":"result","subtype":"success","is_error":false,"result":"'$1'","session_id":"'$sid'","usage":{"input_tokens":1,"cache_creation_input_tokens":9,"cache_read_input_tokens":90,"output_tokens":5}}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in
    *'"interrupt"'*) result stopped;;
    *'"behavior":"allow"'*) result allowed;;
    *ASK*) echo '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}';;
    *LONG*) ;;
    *) result "resumed=$resumed";;
  esac
done
"#;

fn config(dir: &Path, idle: Duration) -> Config {
    let bin = dir.join("claude");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = bin.to_string_lossy().into_owned();
    Config {
        idle_after: idle,
        sweep_every: Duration::from_millis(50),
        make_spec: Box::new(move |w| {
            let spec = Spec { bin: bin.clone(), muya: None, cwd: w.cwd.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: w.model.clone(), project_rules: w.project_rules, permission: w.permission, role_text: w.role_text.clone(), files: w.files };
            Ok(Box::new(spec) as Box<dyn Engine>)
        }),
        ..Config::standard(dir)
    }
}

const NEVER: Duration = Duration::from_secs(3600);
const A: Who = Who::Agent("sid-a");

fn req(dir: &Path, name: &str, task: &str) -> StartReq {
    StartReq { name: name.into(), task: task.into(), cwd: dir.to_string_lossy().into_owned(), ..Default::default() }
}

fn wait(m: &Manager, id: &str, state: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let v = m.view(Who::Operator, id).unwrap();
        if v["state"] == state {
            return v;
        }
        assert!(Instant::now() < end, "never {state}: {v}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().into()
}

fn op(m: &Manager, v: Value, caller: &str, pid: Option<i32>) -> Value {
    m.agent_op(&v.to_string(), caller, pid)
}

#[test]
fn only_the_owner_and_the_operator_reach_an_agent() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let a = id(&m.start(A, req(d.path(), "one", "hello")).unwrap());
    wait(&m, &a, "idle");
    let b = Who::Agent("sid-b");
    for e in [m.send(b, &a, "x"), m.stop(b, &a, true), m.view(b, &a).map(|_| ())] {
        assert!(e.unwrap_err().starts_with("FORBIDDEN"));
    }
    assert!(m.view(b, "one").is_err() && m.list(b).is_empty());
    assert_eq!((m.list(A).len(), m.list(Who::Operator).len()), (1, 1));
    assert_eq!(id(&m.view(A, "one").unwrap()), a);
    let r = op(&m, json!({"op": "read_background_agents"}), "", None);
    assert!(r["error"].as_str().unwrap().starts_with("UNVERIFIED_CALLER"), "{r}");
}

#[test]
fn a_background_agent_cannot_start_another() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let a = id(&m.start(A, req(d.path(), "one", "hello")).unwrap());
    wait(&m, &a, "idle");
    let pid: i32 = std::fs::read_to_string(d.path().join("pids")).unwrap().trim().parse().unwrap();
    let start = json!({"op": "start_background_agent", "name": "two", "task": "t", "cwd": d.path()});
    let r = op(&m, start.clone(), "sid-a", Some(pid));
    assert!(r["error"].as_str().unwrap().starts_with("FORBIDDEN"), "{r}");
    let r = op(&m, start, "sid-a", Some(std::process::id() as i32));
    assert_eq!(r["ok"], true, "{r}");
}

#[test]
fn only_the_operator_lifts_the_limits() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let start = |who, name: &str, permission| m.start(who, StartReq { permission, ..req(d.path(), name, "hello") }).unwrap()["permission"].clone();
    assert_eq!(start(A, "one", Permission::Bypass), "auto");
    assert_eq!(start(A, "two", Permission::Ask), "ask");
    assert_eq!(start(Who::Operator, "three", Permission::Bypass), "bypass");
}

#[test]
fn bad_starts_leave_nothing_behind() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(Config { max_running: 2, ..config(d.path(), NEVER) }, || {});
    let ok = req(d.path(), "one", "hello");
    for bad in [
        StartReq { name: " ".into(), ..ok.clone() },
        StartReq { task: "".into(), ..ok.clone() },
        StartReq { model: "--dangerously-skip-permissions".into(), ..ok.clone() },
        StartReq { cwd: "relative".into(), ..ok.clone() },
        StartReq { cwd: "/nope/nope".into(), ..ok.clone() },
    ] {
        assert!(m.start(A, bad).is_err());
    }
    assert!(m.list(Who::Operator).is_empty());
    m.start(A, ok.clone()).unwrap();
    assert!(m.start(A, ok.clone()).unwrap_err().contains("already running"));
    m.start(A, StartReq { name: "two".into(), ..ok.clone() }).unwrap();
    assert!(m.start(A, StartReq { name: "three".into(), ..ok }).unwrap_err().contains("Close one first"));
    assert_eq!(m.list(Who::Operator).len(), 2);
}

#[test]
fn close_then_send_reopens_the_same_conversation_once() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let a = id(&m.start(A, req(d.path(), "one", "hello")).unwrap());
    let sid = wait(&m, &a, "idle")["sessionId"].clone();
    m.stop(A, "one", true).unwrap();
    // At once, while the old process is still on its way out, and from two callers.
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| m.send(A, "one", "again").unwrap());
        }
    });
    let end = Instant::now() + Duration::from_secs(5);
    while m.view(A, "one").unwrap()["lastReply"] != "resumed=yes" {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(m.view(A, "one").unwrap()["sessionId"], sid);
    assert_eq!(std::fs::read_to_string(d.path().join("pids")).unwrap().lines().count(), 2, "one process per opening");
}

#[test]
fn idle_agents_close_and_working_ones_stay() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), Duration::from_millis(200)), || {});
    let idle = id(&m.start(A, req(d.path(), "idle", "hello")).unwrap());
    let busy = id(&m.start(A, req(d.path(), "busy", "LONG")).unwrap());
    let ask = id(&m.start(A, req(d.path(), "ask", "ASK")).unwrap());
    assert_eq!(wait(&m, &idle, "closed")["error"], Value::Null);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(m.view(A, &busy).unwrap()["state"], "working");
    assert_eq!(m.view(A, &ask).unwrap()["state"], "waiting");
}

#[test]
fn records_survive_a_restart_and_a_lost_process_is_ended() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let a = id(&m.start(A, req(d.path(), "one", "LONG SECRET-WORD")).unwrap());
    let end = Instant::now() + Duration::from_secs(5);
    while m.view(A, &a).unwrap()["hasHistory"] != true {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid: i32 = std::fs::read_to_string(d.path().join("pids")).unwrap().trim().parse().unwrap();
    let file = d.path().join("background-agents.json");
    let on_disk = std::fs::read_to_string(&file).unwrap();
    assert!(!on_disk.contains("SECRET-WORD"));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // A crash: the daemon is gone without closing anything.
    std::mem::forget(m);
    let m = Manager::open(config(d.path(), NEVER), || {});
    let v = m.view(A, &a).unwrap();
    assert_eq!(v["state"], "closed");
    assert!(v["error"].as_str().unwrap().contains("Interrupted"));
    let end = Instant::now() + Duration::from_secs(3);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < end, "the lost process still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    m.send(A, "one", "go on").unwrap();
    assert_eq!(wait(&m, &a, "idle")["lastReply"], "resumed=yes");
}

#[test]
fn an_agent_that_dies_on_opening_is_opened_once() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let a = id(&m.start(A, req(d.path(), "one", "hello")).unwrap());
    wait(&m, &a, "idle");
    m.stop(A, &a, true).unwrap();
    wait(&m, &a, "closed");
    std::fs::write(d.path().join("claude"), "#!/bin/sh\necho x >> opened\necho 'please sign in' >&2\nexit 1\n").unwrap();
    let _ = m.send(A, &a, "again");
    assert_eq!(wait(&m, &a, "failed")["error"], "please sign in");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(std::fs::read_to_string(d.path().join("opened")).unwrap().lines().count(), 1);
}

#[test]
fn unreadable_records_are_set_aside() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("background-agents.json"), "{broken").unwrap();
    assert!(Manager::open(config(d.path(), NEVER), || {}).list(Who::Operator).is_empty());
    assert_eq!(std::fs::read_to_string(d.path().join("background-agents.json.unreadable")).unwrap(), "{broken");
}

#[test]
fn questions_are_answered_by_the_operator_and_changes_are_told() {
    let d = tempfile::tempdir().unwrap();
    let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let t = told.clone();
    let m = Manager::open(config(d.path(), NEVER), move || {
        t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let a = id(&m.start(A, req(d.path(), "one", "ASK")).unwrap());
    let r = op(&m, json!({"op": "read_background_agents", "target": "one", "waitSeconds": 5}), "sid-a", None);
    assert_eq!((r["agent"]["state"].as_str(), r["agent"]["asks"][0]["id"].as_str()), (Some("waiting"), Some("p1")));
    assert!(op(&m, json!({"op": "answer_background_agent", "target": "one", "allow": true}), "sid-a", None)["error"].is_string());
    let before = told.load(std::sync::atomic::Ordering::SeqCst);
    m.answer(&a, "p1", true).unwrap();
    assert_eq!(wait(&m, &a, "idle")["lastReply"], "allowed");
    assert!(told.load(std::sync::atomic::Ordering::SeqCst) > before);
    assert!(m.stop(A, &a, false).is_err(), "nothing to stop");
    assert!(m.remove(&a).is_err(), "still running");
    m.stop(A, &a, true).unwrap();
    wait(&m, &a, "closed");
    m.remove(&a).unwrap();
    assert!(m.list(Who::Operator).is_empty());
}

#[test]
fn the_operator_sees_who_started_it_the_task_and_the_tokens_of_every_process() {
    let d = tempfile::tempdir().unwrap();
    let m = Manager::open(config(d.path(), NEVER), || {});
    let r = op(&m, json!({"op": "start_background_agent", "name": "one", "task": " Count the lines ", "cwd": d.path()}), "sid-a", None);
    assert!(r["agent"]["task"].is_null() && r["agent"]["ownerName"].is_null(), "the caller knows both: {r}");
    assert!(r.get("agents").is_none());
    let a = id(&r["agent"]);
    m.name_owner(&a, "Release work");
    let v = wait(&m, &a, "idle");
    assert_eq!((&v["task"], &v["ownerName"], &v["owner"]), (&json!("Count the lines"), &json!("Release work"), &json!("sid-a")));
    assert_eq!(v["tokens"], json!({"read": 100, "cached": 90, "written": 5}));
    m.stop(A, &a, true).unwrap();
    wait(&m, &a, "closed");
    m.send(A, &a, "more").unwrap();
    assert_eq!(wait(&m, &a, "idle")["tokens"], json!({"read": 200, "cached": 180, "written": 10}), "reopened: the count goes on");
    let r = op(&m, json!({"op": "read_background_agents"}), "sid-a", None);
    assert!(r["agents"][0]["task"].is_null() && r.get("agent").is_none(), "{r}");
    drop(m);
    let m = Manager::open(config(d.path(), NEVER), || {});
    assert_eq!(m.view(A, &a).unwrap()["tokens"]["read"], 200);
}

#[test]
fn records_of_an_older_version_are_still_read() {
    let d = tempfile::tempdir().unwrap();
    let c = config(d.path(), NEVER);
    std::fs::write(&c.file, json!([{"id": "x", "name": "old", "engine": "claude", "model": "", "cwd": "/", "projectRules": false, "owner": "", "sessionId": "s", "hasHistory": true,
        "createdMs": 1, "changedMs": 1, "state": "closed", "lastReply": "r", "error": null, "pid": null}]).to_string()).unwrap();
    let v = Manager::open(c, || {}).view(Who::Operator, "x").unwrap();
    assert_eq!((&v["name"], &v["task"], &v["tokens"]["read"]), (&json!("old"), &json!(""), &json!(0)));
}
