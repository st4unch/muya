//! Ready-made agents (docs/prd-default-agents.md) against a fake `claude` that writes its arguments down.
use muya_core::background::claude::Spec;
use muya_core::background::manager::{Config, Manager, StartReq, Wanted, Who};
use muya_core::background::roles::{Change, Files, Ready, Roles, ROLES};
use muya_core::background::worker::Engine;
use muya_core::background::Permission;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$@" > args
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'
  case "$line" in *SPOIL*) echo spoiled >> src.txt; echo made > build.out;; *COMMIT*) echo more >> src.txt; git -c user.name=a -c user.email=a@example.com commit -qam two;; *BREAK*) echo broken >> src.txt; exit 3;; *DIE*) exit 3;; esac
  echo '{"type":"result","subtype":"success","is_error":false,"result":"done","usage":{"input_tokens":10,"output_tokens":2}}'
done
"#;

type Seen = Arc<Mutex<Vec<Wanted>>>;

fn manager(dir: &Path, claude: Ready, pi: Ready) -> (Arc<Manager>, Seen) {
    let bin = dir.join("claude");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    let (seen, bin) = (Seen::default(), bin.to_string_lossy().into_owned());
    let to = seen.clone();
    let cfg = Config {
        ready: Box::new(move |e| if e == "pi" { pi } else { claude }),
        make_spec: Box::new(move |w| {
            to.lock().unwrap().push(w.clone());
            let w = w.clone();
            let spec = Spec { bin: bin.clone(), muya: None, cwd: w.cwd, env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: w.model, project_rules: false, permission: w.permission, role_text: w.role_text, files: w.files };
            Ok(Box::new(spec) as Box<dyn Engine>)
        }),
        ..Config::standard(dir)
    };
    (Manager::open(cfg, || {}), seen)
}

fn req(dir: &Path, role: &str, task: &str) -> StartReq {
    StartReq { name: format!("{role} {}", &task[..task.len().min(20)]), role: role.into(), task: task.into(), cwd: dir.join("work").to_string_lossy().into_owned(), ..Default::default() }
}

fn wait(m: &Manager, v: &Value, state: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let v = m.view(Who::Operator, v["id"].as_str().unwrap()).unwrap();
        if v["state"] == state {
            return v;
        }
        assert!(Instant::now() < end, "never {state}: {v}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn args(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("work/args")).unwrap()
}

#[test]
fn each_role_brings_its_text_model_and_tools() {
    let d = tempfile::tempdir().unwrap();
    let (m, seen) = manager(d.path(), Ready::Yes, Ready::No);
    for r in &ROLES {
        let v = m.start(Who::Agent("s"), req(d.path(), r.id, "x")).unwrap();
        let v = wait(&m, &v, "idle");
        let a = args(d.path());
        assert!(a.contains(r.text) && a.contains("an agent working in the background"), "{}", r.id);
        assert!(a.contains(&format!("--model\n{}\n", if r.strong { "opus" } else { "sonnet" })), "{a}");
        assert_eq!(a.contains("Edit,Write"), r.files == Files::Change, "{}", r.id);
        assert_eq!(a.contains("denyWrite") && a.contains("failIfUnavailable"), r.files == Files::Read, "{}", r.id);
        assert_eq!((v["role"].as_str(), v["engine"].as_str()), (Some(r.id), Some("claude")));
        assert_eq!(seen.lock().unwrap().last().unwrap().thinking, if r.strong { "high" } else { "medium" });
    }
    let e = m.start(Who::Agent("s"), req(d.path(), "boss", "x")).unwrap_err();
    assert!(e.contains("planner, worker, verifier, recheck"), "{e}");
    // Without a role nothing is added.
    m.start(Who::Agent("s"), req(d.path(), "", "x")).map(|v| wait(&m, &v, "idle")).unwrap();
    let a = args(d.path());
    assert!(!a.contains("Your role") && !a.contains("--model") && !a.contains("--settings"), "{a}");
}

#[test]
fn an_agent_with_the_connected_servers_is_told_once_how_to_use_them() {
    let d = tempfile::tempdir().unwrap();
    let (m, _) = manager(d.path(), Ready::Yes, Ready::No);
    let told = || args(d.path()).matches("found with search_tools and called with run_tool").count();
    for role in ["", "planner", "worker"] {
        let v = m.start(Who::Agent("s"), StartReq { tools: Some(vec!["mcp".into()]), ..req(d.path(), role, "x") }).unwrap();
        wait(&m, &v, "idle");
        assert_eq!(told(), 1, "{role}");
    }
    let v = m.start(Who::Agent("s"), StartReq { tools: Some(vec!["skills".into()]), ..req(d.path(), "worker", "y") }).unwrap();
    let v = wait(&m, &v, "idle");
    assert_eq!(told(), 0);
    let id = v["id"].as_str().unwrap();
    m.attach(Who::Agent("s"), id, &["mcp".into()]).unwrap();
    m.send(Who::Agent("s"), id, "x").unwrap();
    wait(&m, &v, "idle");
    assert_eq!(told(), 1, "attached later");
}

#[test]
fn every_role_runs_on_either_engine_and_automatic_takes_one_that_can() {
    use Ready::{Full, No, Yes};
    let d = tempfile::tempdir().unwrap();
    let r = Roles::open(&d.path().join("roles.json"));
    let role = |id: &str| ROLES.iter().find(|r| r.id == id).unwrap();
    let auto = |id: &str, claude: Ready, pi: Ready| {
        let s = r.start(role(id), "", "", &|e| if e == "pi" { pi } else { claude });
        (s.engine, s.model, s.note)
    };
    let some = |e: &str, m: &str, n: &str| (e.to_string(), m.to_string(), n.to_string());
    assert_eq!(auto("planner", Yes, Yes), some("claude", "opus", ""));
    assert_eq!(auto("recheck", Yes, Yes), some("pi", "", ""));
    assert_eq!(auto("recheck", Yes, No), some("claude", "opus", "Pi is not ready, so Claude does this."));
    assert_eq!(auto("worker", Full, Yes), some("pi", "", "Claude has almost nothing left of its plan, so Pi does this."));
    assert_eq!(auto("worker", Full, Full), some("claude", "sonnet", ""));
    assert_eq!(auto("worker", No, Full).0, "pi");
    assert_eq!((auto("worker", No, No).0, auto("recheck", No, No).0), ("claude".into(), "claude".into()));
    let never = |_: &str| -> Ready { panic!("not automatic") };
    for q in &ROLES {
        assert_eq!(r.start(q, "pi", "", &never), muya_core::background::roles::Start { engine: "pi".into(), ..Default::default() });
        assert_eq!(r.start(q, "claude", "haiku", &never).model, "haiku");
        assert_eq!(r.start(q, "", "openai/x", &never).engine, "pi");
        assert_eq!(r.start(q, "", "haiku", &never).engine, "claude");
    }
}

#[test]
fn the_operator_changes_a_role_and_takes_it_back() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("roles.json");
    let r = Roles::open(&file);
    let row = |r: &Roles| r.list().into_iter().find(|v| v["id"] == "worker").unwrap();
    let text = row(&r)["text"].as_str().unwrap().to_string();
    r.set("worker", Change { engine: "pi".into(), pi_model: "openai/x".into(), text: " Do it my way. ".into(), ..Default::default() }).unwrap();
    let r = Roles::open(&file);
    assert_eq!((&row(&r)["text"], &row(&r)["changed"]), (&json!("Do it my way."), &json!(true)));
    let s = r.start(&ROLES[1], "", "", &|_| panic!("chosen by the operator"));
    assert_eq!((s.engine.as_str(), s.model.as_str()), ("pi", "openai/x"));
    assert!(r.set("worker", Change { engine: "codex".into(), ..Default::default() }).is_err());
    assert!(r.set("worker", Change { claude_model: "--x".into(), ..Default::default() }).is_err());
    assert!(r.set("boss", Change::default()).is_err());
    // The default text, sent back unchanged, is not a change: an update of Muya may improve it.
    r.set("worker", Change { text, ..Default::default() }).unwrap();
    assert_eq!(row(&r)["changed"], false);
    std::fs::write(&file, "{").unwrap();
    assert_eq!(Roles::open(&file).list().len(), 4);
    assert!(file.with_extension("json.unreadable").exists());
}

#[test]
fn a_verifier_that_changes_tracked_files_is_reported() {
    let d = tempfile::tempdir().unwrap();
    let (m, _) = manager(d.path(), Ready::Yes, Ready::No);
    let git = "git init -q && echo a > src.txt && echo b > own.txt && git add . && git -c user.name=a -c user.email=a@example.com commit -qm one && echo mine >> own.txt";
    assert!(std::process::Command::new("/bin/sh").args(["-c", git]).current_dir(d.path().join("work")).status().unwrap().success());
    let v = m.start(Who::Agent("s"), req(d.path(), "verifier", "look")).unwrap();
    assert_eq!(wait(&m, &v, "idle")["touched"], json!([]), "a change from before is not its own");
    m.send(Who::Operator, v["id"].as_str().unwrap(), "SPOIL").unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    while wait(&m, &v, "idle")["touched"] != json!(["src.txt"]) {
        assert!(Instant::now() < end, "{}", wait(&m, &v, "idle"));
        std::thread::sleep(Duration::from_millis(20));
    }
    // Committed, or left behind by an agent that broke off: still reported.
    for (task, state) in [("COMMIT", "idle"), ("BREAK", "failed")] {
        let v = m.start(Who::Agent("s"), req(d.path(), "verifier", task)).unwrap();
        assert_eq!(wait(&m, &v, state)["touched"], json!(["src.txt"]), "{task}");
    }
}

#[test]
fn a_reading_role_is_never_opened_wider_and_uses_are_counted() {
    let d = tempfile::tempdir().unwrap();
    let (m, seen) = manager(d.path(), Ready::Yes, Ready::No);
    let v = m.start(Who::Operator, StartReq { permission: Permission::Bypass, ..req(d.path(), "planner", "x") }).unwrap();
    let idle = wait(&m, &v, "idle");
    assert_eq!((&idle["permission"], &idle["files"]), (&json!("auto"), &json!("read")));
    m.stop(Who::Operator, v["id"].as_str().unwrap(), true).unwrap();
    wait(&m, &v, "closed");
    m.send(Who::Operator, v["id"].as_str().unwrap(), "DIE").unwrap();
    wait(&m, &v, "failed");
    let w = seen.lock().unwrap().last().unwrap().clone();
    assert!(w.files == Files::Read && w.role_text.starts_with(ROLES[0].text), "a reopened agent keeps its role");
    m.remove(v["id"].as_str().unwrap()).unwrap();
    drop(m);
    let (m, _) = manager(d.path(), Ready::Yes, Ready::No);
    let u = m.roles().list()[0]["uses"].clone();
    assert_eq!((&u["started"], &u["failed"], &u["tokens"]["read"], &u["tokens"]["written"]), (&json!(1), &json!(1), &json!(10), &json!(2)), "{u}");
    assert!(!std::fs::read_to_string(d.path().join("background-roles.json")).unwrap().contains("DIE"));
}

#[test]
fn a_task_that_is_too_long_leaves_nothing_behind() {
    let d = tempfile::tempdir().unwrap();
    let (m, seen) = manager(d.path(), Ready::Yes, Ready::No);
    let e = m.start(Who::Agent("s"), req(d.path(), "worker", &"x".repeat(300 * 1024))).unwrap_err();
    assert!(e.contains("too long") && m.list(Who::Operator).is_empty() && seen.lock().unwrap().is_empty(), "{e}");
}

/// A crew waits for a full plan; a member on a model of the operator's providers uses none.
#[test]
fn a_full_plan_does_not_hold_back_a_custom_model() {
    let d = tempfile::tempdir().unwrap();
    let (m, _) = manager(d.path(), Ready::Full, Ready::Full);
    assert!(m.is_full("worker", "claude", "") && m.is_full("", "pi", "openai/example"));
    assert!(!m.is_full("worker", "", "muya-example/m1") && !m.is_full("", "pi", "muya-example/m1"));
}
