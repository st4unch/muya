//! When the owner of a background agent has something to be told, and when that is over (docs/prd-background-agent-notify.md AC-1,
//! AC-2, AC-7, AC-9, AC-10, AC-12). Who tells it, and how, is muyad's part.
use muya_core::background::claude::Spec;
use muya_core::background::manager::{Config, Manager, Who};
use muya_core::background::notice::{Change, OwnerTab, Reason};
use muya_core::background::worker::Engine;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
sid=
while [ $# -gt 0 ]; do case "$1" in --session-id|--resume) sid=$2;; esac; shift; done
result() { echo '{"type":"result","subtype":"success","is_error":'$2',"result":"'$1'","session_id":"'$sid'"}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in
    *'"interrupt"'*) result stopped false;;
    *'"behavior":"allow"'*) case "$n" in 1) n=2; echo '{"type":"control_request","request_id":"p2","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}';; *) result allowed false;; esac;;
    *TWICE*) n=1; echo '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}';;
    *DIE*) exit 3;;
    *SLOW*) sleep 0.4; result slow false;;
    *LONG*) ;;
    *) result ok false;;
  esac
done
"#;

struct Bench {
    dir: tempfile::TempDir,
    m: Arc<Manager>,
    rings: Arc<AtomicUsize>,
}

fn open(dir: &Path) -> (Arc<Manager>, Arc<AtomicUsize>) {
    let bin = dir.join("claude");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = bin.to_string_lossy().into_owned();
    let m = Manager::open(
        Config {
            make_spec: Box::new(move |w| {
                let spec = Spec { bin: bin.clone(), muya: None, cwd: w.cwd.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: w.model.clone(), project_rules: w.project_rules, permission: w.permission, role_text: w.role_text.clone(), files: w.files };
                Ok(Box::new(spec) as Box<dyn Engine>)
            }),
            ..Config::standard(dir)
        },
        || {},
    );
    let rings = Arc::new(AtomicUsize::new(0));
    let r = rings.clone();
    m.on_notice(move || {
        r.fetch_add(1, Ordering::SeqCst);
    });
    (m, rings)
}

fn bench() -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let (m, rings) = open(dir.path());
    Bench { dir, m, rings }
}

fn tab(name: &str) -> OwnerTab {
    OwnerTab { tab: name.into(), program: "codex".into(), pid: 50, started: 5, conversation: String::new() }
}

impl Bench {
    /// As the session `codex-tab-1`, whose name comes again in another tab after a cold start.
    fn op(&self, v: Value, from: Option<OwnerTab>) -> Value {
        self.m.agent_op_in(&v.to_string(), "codex-tab-1", None, from)
    }

    fn start(&self, name: &str, task: &str, more: Value) -> (String, Value) {
        let mut v = json!({"op": "start_background_agent", "name": name, "task": task, "cwd": self.dir.path()});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let r = self.op(v, Some(tab("t")));
        (r["agent"]["id"].as_str().unwrap_or_else(|| panic!("{r}")).into(), r)
    }

    fn until(&self, id: &str, state: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while self.m.view(Who::Operator, id).unwrap()["state"] != state {
            assert!(Instant::now() < end, "never {state}: {}", self.m.view(Who::Operator, id).unwrap());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn due(&self) -> Vec<Reason> {
        self.m.notices().iter().map(|n| n.due.reason).collect()
    }

    fn end_all(&self) {
        for n in self.m.notices() {
            assert!(self.m.change_notice(&n.id, n.due.since_ms, Change::Ended));
        }
    }
}

#[test]
fn an_end_a_failure_and_a_question_are_due_once_each() {
    let b = bench();
    let (one, r) = b.start("one", "hello", json!({}));
    assert_eq!((&r["notify"], &r["notifyReason"]), (&json!(true), &Value::Null), "{r}");
    b.until(&one, "idle");
    assert_eq!(b.due(), [Reason::Finished]);
    let n = b.m.notices().remove(0);
    assert_eq!((n.name.as_str(), n.owner.as_str(), &n.tab, n.reading), ("one", "codex-tab-1", &tab("t"), false));
    assert!(b.rings.load(Ordering::SeqCst) >= 1);
    b.end_all();
    let (two, _) = b.start("two", "DIE", json!({}));
    b.until(&two, "failed");
    assert_eq!(b.due(), [Reason::Failed]);
    b.end_all();
    // Two questions in one turn, then its end.
    let (three, _) = b.start("three", "TWICE", json!({"permission": "ask"}));
    b.until(&three, "waiting");
    assert_eq!(b.due(), [Reason::Waiting]);
    b.end_all();
    b.m.answer(&three, "p1", true).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while b.m.view(Who::Operator, &three).unwrap()["asks"][0]["id"] != "p2" {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(b.due().is_empty(), "one per turn");
    b.m.answer(&three, "p2", true).unwrap();
    b.until(&three, "idle");
    assert_eq!(b.due(), [Reason::Finished]);
}

#[test]
fn a_question_answered_before_its_owner_heard_of_it_is_not_told() {
    let b = bench();
    let (id, _) = b.start("one", "TWICE", json!({"permission": "ask"}));
    b.until(&id, "waiting");
    assert_eq!(b.due(), [Reason::Waiting]);
    let first = b.m.notices()[0].due.since_ms;
    b.m.answer(&id, "p1", true).unwrap();
    // The next question of the same turn is a new one for the owner.
    let end = Instant::now() + Duration::from_secs(5);
    while b.m.view(Who::Operator, &id).unwrap()["asks"][0]["id"] != "p2" || b.m.notices().is_empty() || b.m.notices()[0].due.since_ms == first {
        assert!(Instant::now() < end, "{:?}", b.due());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(b.due(), [Reason::Waiting]);
}

#[test]
fn a_later_turn_is_told_again_also_after_a_stop() {
    let b = bench();
    let (id, _) = b.start("one", "hello", json!({}));
    for _ in 0..20 {
        b.until(&id, "idle");
        assert_eq!(b.due(), [Reason::Finished], "an answer that comes at once is the end of a turn too");
        let r = b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "again"}), Some(tab("t")));
        assert_eq!(r["ok"], true, "{r}");
    }
    b.until(&id, "idle");
    // Another program under the same caller name cannot end what the owner is still to hear.
    b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "LONG"}), Some(tab("u")));
    assert_eq!(b.due(), [Reason::Finished]);
    b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "LONG"}), Some(tab("t")));
    b.until(&id, "working");
    assert!(b.due().is_empty(), "a new message ends the notice before it");
    b.op(json!({"op": "stop_background_agent", "target": "one"}), Some(tab("t")));
    b.until(&id, "idle");
    assert!(b.due().is_empty(), "it was stopped by its owner");
    b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "again"}), Some(tab("t")));
    b.until(&id, "idle");
    assert_eq!(b.due(), [Reason::Finished]);
    b.op(json!({"op": "stop_background_agent", "target": "one", "close": true}), Some(tab("t")));
    assert!(b.due().is_empty());
}

#[test]
fn nothing_is_due_without_notify_or_without_a_tab() {
    let b = bench();
    let (id, r) = b.start("off", "hello", json!({"notify": false}));
    assert_eq!((&r["notify"], &r["notifyReason"]), (&json!(false), &Value::Null), "{r}");
    b.until(&id, "idle");
    let r = b.op(json!({"op": "start_background_agent", "name": "out", "task": "hello", "cwd": b.dir.path()}), None);
    assert!(r["notify"] == false && r["notifyReason"].as_str().unwrap().contains("No Muya tab"), "{r}");
    b.until(r["agent"]["id"].as_str().unwrap(), "idle");
    let v = b.m.start(Who::Operator, serde_json::from_value(json!({"name": "op", "task": "hello", "cwd": b.dir.path()})).unwrap()).unwrap();
    b.until(v["id"].as_str().unwrap(), "idle");
    assert!(b.due().is_empty());
    for k in ["notify", "noticeDue", "ownerTab"] {
        assert!(r["agent"].get(k).is_none() && v.get(k).is_none(), "{k} is Muya's own");
    }
}

#[test]
fn reading_ends_it_only_for_the_owner_and_once_the_answer_is_out() {
    let b = bench();
    let (id, _) = b.start("one", "hello", json!({}));
    b.until(&id, "idle");
    let read = |wait: u64| json!({"op": "read_background_agents", "target": "one", "waitSeconds": wait});
    // The list names nobody.
    b.op(json!({"op": "read_background_agents"}), Some(tab("t")));
    b.m.answered(&id, true);
    assert_eq!(b.due(), [Reason::Finished]);
    // Another program that got the same tab number after a cold start.
    b.op(read(0), Some(tab("u")));
    b.m.answered(&id, true);
    assert_eq!(b.due(), [Reason::Finished]);
    // The answer could not be written.
    b.op(read(0), Some(tab("t")));
    assert!(b.m.notices()[0].reading);
    b.m.answered(&id, false);
    assert!(!b.m.notices()[0].reading);
    b.op(read(0), Some(tab("t")));
    b.m.answered(&id, true);
    assert!(b.due().is_empty());

    // While it waits: due as well, but held until the answer is out.
    b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "SLOW"}), Some(tab("t")));
    let r = b.op(read(5), Some(tab("t")));
    assert_eq!(r["agent"]["lastReply"], "slow", "{r}");
    let n = b.m.notices();
    assert!(n.len() == 1 && n[0].reading, "{n:?}");
    b.m.answered(&id, true);
    assert!(b.due().is_empty());

    // The wait ends before the turn does: the end is told.
    b.op(json!({"op": "send_to_background_agent", "target": "one", "text": "LONG"}), Some(tab("t")));
    assert_eq!(b.op(read(1), Some(tab("t")))["agent"]["state"], "working");
    b.m.answered(&id, true);
    b.m.stop(Who::Operator, &id, false).unwrap();
}

#[test]
fn it_survives_a_restart_and_an_interrupted_turn_is_told() {
    let b = bench();
    let (one, _) = b.start("one", "hello", json!({}));
    b.until(&one, "idle");
    let (two, _) = b.start("two", "LONG", json!({}));
    b.until(&two, "working");
    let (off, _) = b.start("off", "LONG", json!({"notify": false}));
    b.until(&off, "working");
    let before = b.m.notices().remove(0);
    assert!(b.m.change_notice(&one, before.due.since_ms, Change::Told));
    let again = tempfile::tempdir().unwrap();
    std::fs::copy(b.dir.path().join("background-agents.json"), again.path().join("background-agents.json")).unwrap();
    let mut left: Value = serde_json::from_slice(&std::fs::read(again.path().join("background-agents.json")).unwrap()).unwrap();
    // The copy must not end the processes of the first one.
    left.as_array_mut().unwrap().iter_mut().for_each(|r| r["pid"] = Value::Null);
    std::fs::write(again.path().join("background-agents.json"), left.to_string()).unwrap();
    let (m, _) = open(again.path());
    let n = m.notices();
    assert_eq!(n.iter().map(|n| (n.name.as_str(), n.due.reason)).collect::<Vec<_>>(), [("one", Reason::Finished), ("two", Reason::Interrupted)]);
    assert!(n[0].due.told && n[0].due.since_ms == before.due.since_ms, "{n:?}");
    m.remove(&one).unwrap();
    assert_eq!(m.notices().len(), 1);
}

#[test]
fn records_of_an_older_version_are_read_and_tell_nobody() {
    let d = tempfile::tempdir().unwrap();
    let old = json!([{"id": "a", "name": "old", "engine": "claude", "model": "", "cwd": "/tmp", "projectRules": false, "owner": "sid", "sessionId": "", "hasHistory": false, "createdMs": 1, "changedMs": 1, "state": "working", "lastReply": "", "error": null, "pid": null}]);
    std::fs::write(d.path().join("background-agents.json"), old.to_string()).unwrap();
    let (m, _) = open(d.path());
    assert_eq!(m.list(Who::Operator).len(), 1);
    assert!(m.notices().is_empty());
}
