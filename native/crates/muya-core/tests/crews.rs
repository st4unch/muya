//! Crews (docs/prd-agent-crews.md): what a definition may say, and how a run goes on, repeats and ends. The agents are a fake `claude`
//! that answers from a script.
use muya_core::background::claude::Spec;
use muya_core::background::crew::{self, Crew};
use muya_core::background::crew_run::{self, Crews, RunReq};
use muya_core::background::manager::{self, Manager, Who};
use muya_core::background::roles::Ready;
use muya_core::background::worker::Engine;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Answers item X with the next entry of `script[X]`; the last one repeats. Each entry: `{reply, sleep, error, write, stubborn}`. `write`
/// changes that file of the folder, `stubborn` takes that long to leave.
const FAKE: &str = r#"#!/usr/bin/python3 -I
import fcntl, json, os, queue, re, signal, sys, threading, time
d = os.path.dirname(os.path.abspath(__file__))
sid = next((sys.argv[i + 1] for i, a in enumerate(sys.argv) if a in ("--session-id", "--resume")), "")
def out(v): print(json.dumps(v), flush=True)
def log(v): open(d + "/log", "a").write(json.dumps(v) + "\n")
heard = queue.Queue()
def listen():
    for line in sys.stdin: heard.put(json.loads(line))
    heard.put(None)
threading.Thread(target=listen, daemon=True).start()
while True:
    v = heard.get()
    if v is None: break
    if v["type"] != "user": continue
    out({"type": "user", "isReplay": True, "uuid": v["uuid"]})
    text = v["message"]["content"]
    text = text if isinstance(text, str) else text[0]["text"]
    item = re.search(r"Your item: .* \((\S+)\)\n", text).group(1)
    with open(d + "/lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        script = json.load(open(d + "/script.json")).get(item, [{}])
        before = [json.loads(l) for l in open(d + "/log")] if os.path.exists(d + "/log") else []
        n = sum(1 for l in before if l["item"] == item and l["at"] == "start")
        log({"at": "start", "item": item, "pid": os.getpid(), "sid": sid, "prompt": text, "args": sys.argv})
    a = script[min(n, len(script) - 1)]
    if "stubborn" in a:
        def leave(*_):
            time.sleep(a["stubborn"]); log({"at": "end", "item": item}); os._exit(0)
        signal.signal(signal.SIGTERM, leave)
    if "write" in a: open(a["write"], "a").write("more\n")
    end, stopped = time.time() + a.get("sleep", 0), False
    while time.time() < end and not stopped:
        try: m = heard.get(timeout=min(0.05, max(0.001, end - time.time())))
        except queue.Empty: continue
        if m is None and "stubborn" not in a: os._exit(0)
        stopped = m is not None and m.get("request", {}).get("subtype") == "interrupt"
    log({"at": "end", "item": item})
    if stopped:
        out({"type": "result", "subtype": "error_during_execution", "is_error": True, "session_id": sid, "usage": {}})
        continue
    r = a.get("reply", {"status": "done", "summary": "did " + item, "proof": ["seen"]})
    r = r if isinstance(r, str) else "Here it is.\n```json\n" + json.dumps(r) + "\n```"
    out({"type": "result", "subtype": "success", "is_error": "error" in a, "result": a.get("error", r), "session_id": sid, "usage": {"input_tokens": 1, "output_tokens": 5}})
"#;

struct Bench {
    dir: tempfile::TempDir,
    crews: Arc<Crews>,
    agents: Arc<Manager>,
    full: Arc<AtomicBool>,
}

fn quick(dir: &Path) -> crew_run::Config {
    crew_run::Config { every: Duration::from_millis(20), again: Duration::from_millis(100), awake: None, ..crew_run::Config::standard(dir) }
}

fn open(dir: &Path, full: &Arc<AtomicBool>, max: usize) -> (Arc<Manager>, Arc<Crews>) {
    open_with(dir, full, max, quick(dir))
}

fn open_with(dir: &Path, full: &Arc<AtomicBool>, max: usize, cfg: crew_run::Config) -> (Arc<Manager>, Arc<Crews>) {
    let bin = dir.join("claude").to_string_lossy().into_owned();
    let is_full = full.clone();
    let agents = Manager::open(
        manager::Config {
            sweep_every: Duration::from_millis(50),
            max_running: max,
            ready: Box::new(move |e| if e == "pi" { Ready::No } else if is_full.load(Ordering::Relaxed) { Ready::Full } else { Ready::Yes }),
            make_spec: Box::new(move |w| {
                let spec = Spec { bin: bin.clone(), muya: None, cwd: w.cwd.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: w.model.clone(), project_rules: w.project_rules, permission: w.permission, role_text: w.role_text.clone(), files: w.files };
                Ok(Box::new(spec) as Box<dyn Engine>)
            }),
            ..manager::Config::standard(dir)
        },
        || {},
    );
    let crews = Crews::open(cfg, agents.clone(), || {});
    (agents, crews)
}

fn bench(script: Value) -> Bench {
    bench_with(script, quick)
}

fn bench_with(script: Value, cfg: impl Fn(&Path) -> crew_run::Config) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("claude"), FAKE).unwrap();
    std::fs::set_permissions(dir.path().join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("script.json"), script.to_string()).unwrap();
    std::fs::create_dir(dir.path().join("work")).unwrap();
    let full = Arc::new(AtomicBool::new(false));
    let (agents, crews) = open_with(dir.path(), &full, 6, cfg(dir.path()));
    Bench { dir, crews, agents, full }
}

const A: Who = Who::Agent("sid-a");

impl Bench {
    fn cwd(&self) -> String {
        self.dir.path().join("work").to_string_lossy().into_owned()
    }

    fn run(&self, crew: Value, only: &[&str]) -> String {
        self.crews.save(serde_json::from_value(crew.clone()).unwrap()).unwrap();
        let q = RunReq { name: crew["name"].as_str().unwrap().into(), goal: "The goal".into(), cwd: self.cwd(), only: only.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        self.crews.run(A, q).unwrap()["id"].as_str().unwrap().into()
    }

    fn until(&self, run: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let v = self.crews.view(A, run).unwrap();
            if ok(&v) {
                return v;
            }
            assert!(Instant::now() < end, "never {what}: {v:#}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn ends(&self, run: &str, state: &str) -> Value {
        self.until(run, state, |v| v["state"] == state)
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn starts(&self, item: &str) -> Vec<Value> {
        self.log().into_iter().filter(|l| l["at"] == "start" && l["item"] == item).collect()
    }

    /// The most items at work at once.
    fn together(&self) -> i32 {
        let (mut now, mut most) = (0, 0);
        for l in self.log() {
            now += if l["at"] == "start" { 1 } else { -1 };
            most = most.max(now);
        }
        most
    }
}

fn step(id: &str, member: &str, after: &[&str], files: &[&str]) -> Value {
    json!({"id": id, "title": format!("Do {id}"), "member": member, "task": "Work", "done": ["It is there"], "after": after, "files": files})
}

fn check(after: &[&str]) -> Value {
    json!({"id": "check", "title": "Check", "kind": "check", "member": "judge", "task": "Look", "after": after})
}

fn crew(steps: Value) -> Value {
    json!({"name": "Test crew", "members": [
        {"id": "boss", "files": "read", "does": "Plans"},
        {"id": "hand", "files": "change", "does": "Works with care"},
        {"id": "judge", "files": "check", "does": "Judges"}], "steps": steps})
}

fn item<'a>(run: &'a Value, id: &str) -> &'a Value {
    run["items"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap_or_else(|| panic!("no {id} in {run:#}"))
}

fn passed() -> Value {
    json!({"reply": {"status": "done", "summary": "all good", "passed": true, "proof": ["opened it"], "failed": []}})
}

fn failed(id: &str) -> Value {
    json!({"reply": {"status": "done", "summary": "not good", "passed": false, "failed": [{"item": id, "why": "the title is missing"}]}})
}

#[test]
fn a_definition_that_cannot_work_is_refused_with_the_reason() {
    let refused = |v: Value, why: &str| {
        let e = serde_json::from_value::<Crew>(v).map_err(|e| e.to_string()).and_then(|c| c.check()).unwrap_err();
        assert!(e.contains(why), "{e}");
    };
    refused(crew(json!([step("a", "nobody", &[], &[])])), "The members are: boss, hand, judge");
    refused(crew(json!([step("a", "hand", &["b"], &[]), step("b", "hand", &["a"], &[])])), "in a circle: a, b");
    refused(crew(json!([step("a", "hand", &["x"], &[])])), "\"x\", which does not exist");
    refused(crew(json!([step("a", "hand", &[], &[]), step("a", "hand", &[], &[])])), "Two steps");
    refused(crew(json!([{"id": "a", "title": "A", "member": "hand", "task": "Work"}])), "at least one condition");
    refused(crew(json!([step("a", "judge", &[], &[]), check(&["a"])])), "would check work it did itself");
    let mut c = crew(json!([step("a", "boss", &[], &[]), check(&["a"])]));
    c["steps"][1]["member"] = json!("hand");
    refused(c, "may change files");
    refused(crew(json!([step("a", "hand", &[], &["../other"])])), "inside the folder");
    refused(crew(json!([step("a", "hand", &[], &["/etc"])])), "inside the folder");
    refused(crew(json!([{"id": "a", "title": "A", "member": "hand", "task": "W", "done": ["x"], "kind": "crew"}])), "work, plan or check");
    refused(crew(json!([{"id": "a", "title": "A", "member": "hand", "task": "W", "done": ["x"], "retries": 3}])), "retries");
    let mut c = crew(json!([step("a", "hand", &[], &[])]));
    c["limits"] = json!({"tries": 99});
    refused(c, "tries 1 to 5");
    for c in crew::built_ins() {
        c.check().unwrap_or_else(|e| panic!("{}: {e}", c.name));
    }
}

#[test]
fn paths_collide_when_one_holds_the_other() {
    let o = |a: &[&str], b: &[&str]| {
        let c = |f: &[&str]| crew::claims("/w", &f.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        crew::overlap(&c(a), &c(b))
    };
    assert!(o(&["src"], &["src/a.rs"]) && o(&["src/*.rs"], &["src/b.rs"]) && o(&[], &["x"]) && o(&["README.md"], &["./readme.md"]) && o(&["*"], &["x"]));
    assert!(!o(&["src/a.rs"], &["src/b.rs"]) && !o(&["src"], &["src2"]));
    assert!(!crew::overlap(&crew::claims("/w/one", &[]), &crew::claims("/w/two", &[])) && crew::overlap(&crew::claims("/w", &[]), &crew::claims("/w/two", &["x".into()])));
}

#[test]
fn a_plan_adds_items_and_only_free_ones_run_together() {
    let todo = json!([
        step("one", "hand", &[], &["a.txt"]), step("two", "hand", &[], &["b.txt"]), step("three", "hand", &["one"], &["c.txt"]),
    ]);
    let slow = json!([{"sleep": 0.4}]);
    let b = bench(json!({"plan": [{"reply": {"status": "done", "summary": "three items", "todo": todo}}], "plan.one": slow, "plan.two": slow, "check": [passed()]}));
    let id = b.run(crew(json!([{"id": "plan", "title": "Plan", "kind": "plan", "member": "boss", "task": "Plan it"}, check(&["plan"])])), &[]);
    let r = b.ends(&id, "done");
    assert_eq!(r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect::<Vec<_>>(), ["plan", "plan.one", "plan.two", "plan.three", "check"]);
    assert_eq!((b.together(), r["turns"].as_u64(), r["tokens"]["written"].as_u64()), (2, Some(5), Some(25)));
    let three = &b.starts("plan.three")[0]["prompt"];
    assert!(three.as_str().unwrap().contains("did plan.one") && !three.as_str().unwrap().contains("did plan.two"), "{three}");
    let c = b.starts("check")[0]["prompt"].as_str().unwrap().to_string();
    assert!(c.contains("[plan.one]") && c.contains("[plan.three]") && c.contains("It is there"), "{c}");
    assert!(b.starts("plan.one")[0]["args"].to_string().contains("Works with care"));
    let end = Instant::now() + Duration::from_secs(5);
    while b.agents.list(Who::Operator).iter().any(|a| a["state"] != "closed") {
        assert!(Instant::now() < end, "agents of a finished run stay open: {:?}", b.agents.list(Who::Operator));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn items_on_the_same_files_take_turns_even_across_runs() {
    let slow = json!([{"sleep": 0.3}]);
    let b = bench(json!({"a": slow, "b": slow, "c": slow}));
    let one = b.run(crew(json!([step("a", "hand", &[], &["src"]), step("b", "hand", &[], &["src/x"])])), &[]);
    let mut other = crew(json!([step("c", "hand", &[], &[])]));
    other["name"] = json!("Other");
    let two = b.run(other, &[]);
    b.ends(&one, "done");
    b.ends(&two, "done");
    assert_eq!(b.together(), 1);
}

#[test]
fn a_failed_check_sends_the_item_back_and_looks_again() {
    let b = bench(json!({"check": [failed("a"), passed()]}));
    let mut look = check(&["a", "b"]);
    look["done"] = json!(["Both fit together"]);
    let mut fine = passed();
    fine["reply"]["proof"] = json!(["read both"]);
    std::fs::write(b.dir.path().join("script.json"), json!({"check": [failed("a"), fine]}).to_string()).unwrap();
    let id = b.run(crew(json!([step("a", "hand", &[], &["a"]), step("b", "hand", &[], &["b"]), look])), &[]);
    let r = b.ends(&id, "done");
    let (a, c) = (b.starts("a"), b.starts("check"));
    assert_eq!((a.len(), b.starts("b").len(), c.len()), (2, 1, 2));
    assert!(a[1]["prompt"].as_str().unwrap().contains("the title is missing") && a[1]["prompt"].as_str().unwrap().contains("the goal counts"));
    assert!(c[0]["prompt"].as_str().unwrap().contains("Evidence given:\n- seen"), "{}", c[0]["prompt"]);
    assert_eq!(a[0]["sid"], a[1]["sid"], "the one who did it goes on, with its memory");
    assert_ne!(c[0]["sid"], c[1]["sid"], "each check is by someone new");
    assert_eq!(item(&r, "a")["tries"], 2);
}

#[test]
fn a_check_that_never_passes_ends_at_the_last_try() {
    let b = bench(json!({"check": [failed("a")]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[]), check(&["a"])])), &[]);
    let r = b.ends(&id, "needsYou");
    assert_eq!((b.starts("a").len(), b.starts("check").len(), item(&r, "a")["state"].as_str()), (3, 3, Some("failed")));
    assert!(r["note"].as_str().unwrap().contains("\"Do a\" did not succeed after 3 tries"), "{r}");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(b.starts("a").len(), 3, "nothing goes on by itself");
    std::fs::write(b.dir.path().join("script.json"), json!({"check": [passed()]}).to_string()).unwrap();
    b.crews.go_on(A, &id, "", "Use the short title").unwrap();
    b.ends(&id, "done");
    assert!(b.starts("a")[3]["prompt"].as_str().unwrap().contains("Use the short title"));
}

#[test]
fn an_answer_without_evidence_is_not_done() {
    let b = bench(json!({"a": [
        {"reply": "All done!"}, {"reply": {"status": "done", "summary": "done", "proof": []}}, {"reply": {"status": "done", "summary": "ok", "proof": ["ls shows it"]}}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    let r = b.ends(&id, "done");
    let s = b.starts("a");
    assert!(s[1]["prompt"].as_str().unwrap().contains("JSON block") && s[2]["prompt"].as_str().unwrap().contains("one piece of evidence for each of the 1 conditions"));
    assert_eq!((item(&r, "a")["proof"][0].as_str(), item(&r, "a")["tries"].as_u64()), (Some("ls shows it"), Some(3)));
}

#[test]
fn a_question_waits_for_its_answer_while_the_rest_goes_on() {
    let b = bench(json!({"a": [{"reply": {"status": "blocked", "question": "Red or blue?"}}, {}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &["a"]), step("b", "hand", &[], &["b"]), step("c", "hand", &["a"], &["c"])])), &[]);
    let r = b.ends(&id, "needsYou");
    assert_eq!((item(&r, "a")["state"].as_str(), item(&r, "a")["reason"].as_str(), item(&r, "b")["state"].as_str(), item(&r, "c")["state"].as_str()), (Some("blocked"), Some("Red or blue?"), Some("done"), Some("open")));
    assert!(b.crews.go_on(A, &id, "a", " ").unwrap_err().contains("Write the answer"));
    assert!(b.crews.go_on(A, &id, "b", "x").unwrap_err().contains("These are: a"));
    assert!(b.crews.go_on(Who::Agent("sid-b"), &id, "a", "Blue").unwrap_err().starts_with("FORBIDDEN"));
    b.crews.go_on(A, &id, "a", "Blue").unwrap();
    b.ends(&id, "done");
    assert!(b.starts("a")[1]["prompt"].as_str().unwrap().contains("The answer to that: Blue"));
}

#[test]
fn a_used_up_plan_is_waited_out_and_costs_no_try() {
    let b = bench(json!({"a": [{"error": "You've hit your limit · resets 3pm"}, {}]}));
    b.full.store(true, Ordering::Relaxed);
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    let r = b.ends(&id, "waiting");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((b.starts("a").len(), item(&r, "a")["tries"].as_u64(), r["turns"].as_u64()), (0, Some(0), Some(0)));
    b.full.store(false, Ordering::Relaxed);
    let r = b.ends(&id, "done");
    assert_eq!((b.starts("a").len(), item(&r, "a")["tries"].as_u64(), r["turns"].as_u64()), (2, Some(1), Some(1)), "the limit in the middle of a turn does not count either");
}

#[test]
fn other_agents_in_all_places_only_delay_a_run() {
    let b = bench(json!({"a": [{"sleep": 0.2}], "b": [{"sleep": 0.2}]}));
    let (_, crews) = { let d = b.dir.path().join("two"); std::fs::create_dir(&d).unwrap(); for f in ["claude", "script.json"] { std::fs::copy(b.dir.path().join(f), d.join(f)).unwrap(); } open(&d, &b.full, 1) };
    crews.save(serde_json::from_value(crew(json!([step("a", "hand", &[], &["a"]), step("b", "hand", &[], &["b"])]))).unwrap()).unwrap();
    let id = crews.run(A, RunReq { name: "test crew".into(), goal: "g".into(), cwd: b.cwd(), ..Default::default() }).unwrap()["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(20);
    let r = loop {
        let r = crews.view(A, &id).unwrap();
        if r["state"] == "done" { break r; }
        assert!(Instant::now() < end && r["state"] == "running", "{r:#}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!((r["turns"].as_u64(), item(&r, "b")["tries"].as_u64()), (Some(2), Some(1)));
}

#[test]
fn all_turns_together_have_an_end() {
    let b = bench(json!({}));
    let mut c = crew(json!([step("a", "hand", &[], &[]), step("b", "hand", &["a"], &[]), step("c", "hand", &["b"], &[])]));
    c["limits"] = json!({"turns": 2});
    let id = b.run(c, &[]);
    let r = b.ends(&id, "needsYou");
    assert_eq!((b.log().len(), r["note"].as_str()), (4, Some("All 2 turns of this run are used. Not done: \"Do c\".")));
    b.crews.go_on(A, &id, "", "").unwrap();
    b.ends(&id, "done");
}

#[test]
fn a_run_goes_on_after_a_restart() {
    let b = bench(json!({"a": [{}], "b": [{"sleep": 30}, {}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[]), step("b", "hand", &["a"], &[])])), &[]);
    let end = Instant::now() + Duration::from_secs(10);
    while b.starts("b").is_empty() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    b.until(&id, "b saved as working", |r| item(r, "b")["agent"] != "");
    std::thread::sleep(Duration::from_millis(100));
    // Another muyad on a copy of the same files, as after a crash.
    let d = b.dir.path().join("next");
    std::fs::create_dir(&d).unwrap();
    for f in std::fs::read_dir(b.dir.path()).unwrap().flatten().filter(|f| f.path().is_file()) {
        std::fs::copy(f.path(), d.join(f.file_name())).unwrap();
    }
    let (agents, crews) = open(&d, &b.full, 6);
    let b2 = Bench { dir: tempfile::tempdir().unwrap(), crews, agents, full: b.full.clone() };
    let r = b2.ends(&id, "done");
    assert_eq!((item(&r, "a")["tries"].as_u64(), item(&r, "b")["tries"].as_u64()), (Some(1), Some(2)));
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert!(log.lines().last().is_some() && log.contains("Muya was restarted in the middle of it"), "{log}");
}

#[test]
fn a_part_of_a_crew_runs_alone_and_a_stopped_run_can_go_on() {
    let b = bench(json!({"b": [{"sleep": 30}, {}]}));
    let c = crew(json!([step("a", "hand", &[], &[]), step("b", "hand", &["a"], &[]), check(&["b"])]));
    let id = b.run(c, &["b"]);
    b.until(&id, "b at work", |r| item(r, "b")["agent"] != "");
    let end = Instant::now() + Duration::from_secs(10);
    while b.starts("b").is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    b.crews.stop(A, &id).unwrap();
    assert!(b.crews.stop(A, &id).is_err() && b.crews.view(A, &id).unwrap()["items"].as_array().unwrap().len() == 1);
    b.crews.go_on(A, &id, "", "").unwrap();
    b.ends(&id, "done");
    assert!(b.starts("a").is_empty() && b.starts("check").is_empty());
    let q = RunReq { name: "Test crew".into(), goal: "g".into(), cwd: b.cwd(), only: vec!["zz".into()], ..Default::default() };
    assert!(b.crews.run(A, q).unwrap_err().contains("Its steps are: a, b, check"));
}

#[test]
fn an_old_answer_does_not_count_when_a_later_turn_is_cut_off() {
    let b = bench(json!({"a": [{}, {"sleep": 30}, {}], "check": [failed("a"), passed()]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[]), check(&["a"])])), &[]);
    let r = b.until(&id, "a again", |r| item(r, "a")["tries"] == 2 && b.starts("a").len() == 2);
    b.agents.stop(Who::Operator, item(&r, "a")["agent"].as_str().unwrap(), true).unwrap();
    let r = b.ends(&id, "needsYou");
    assert_eq!((item(&r, "a")["state"].as_str(), b.starts("a").len()), (Some("blocked"), 2), "closed by hand: it does not start again by itself");
    b.crews.go_on(A, &id, "", "Go on").unwrap();
    b.ends(&id, "done");
    assert_eq!((b.starts("a").len(), b.starts("check").len()), (3, 2));
}

#[test]
fn a_check_alone_judges_the_goal() {
    let b = bench(json!({"check": [{"reply": {"status": "done", "summary": "The goal is met", "passed": true, "proof": ["read it"]}}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[]), check(&["a"])])), &["check"]);
    assert_eq!(item(&b.ends(&id, "done"), "check")["summary"], "The goal is met");
    let p = b.starts("check")[0]["prompt"].as_str().unwrap().to_string();
    assert!(p.contains("\"passed\"") && !p.contains("\"failed\""), "{p}");
}

/// Two real runs ended as failed because the check had no network or no shell for one point.
#[test]
fn what_a_check_could_not_test_fails_nothing_and_is_reported() {
    let b = bench(json!({"check": [{"reply": {"status": "done", "summary": "good", "passed": true, "proof": ["read it"], "failed": [], "untested": ["the download: no network"]}}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[]), check(&["a"])])), &["a", "check"]);
    let run = b.ends(&id, "done");
    assert_eq!(item(&run, "check")["summary"], "good\nNot tested: the download: no network");
    assert_eq!(b.starts("a").len(), 1);
    assert!(b.starts("check")[0]["prompt"].as_str().unwrap().contains("\"untested\""));
}

#[test]
fn a_crew_is_written_from_a_wish_and_kept_when_it_is_valid() {
    let mut good = crew(json!([step("a", "hand", &[], &[]), check(&["a"])]));
    good["name"] = json!("Hospital");
    let mut bad = good.clone();
    bad["steps"][0]["member"] = json!("doctor");
    let b = bench(json!({"write": [{"reply": {"status": "done", "summary": "x", "crew": bad}}, {"reply": {"status": "done", "summary": "x", "crew": good}}]}));
    let id = b.crews.build("A hospital crew", "").unwrap()["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(20);
    while b.crews.view(Who::Operator, &id).unwrap()["state"] != "done" {
        assert!(Instant::now() < end, "{:#}", b.crews.view(Who::Operator, &id).unwrap());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(b.starts("write")[1]["prompt"].as_str().unwrap().contains("there is no member \\\"doctor\\\"") || b.starts("write")[1]["prompt"].as_str().unwrap().contains("there is no member \"doctor\""));
    assert_eq!((b.crews.crews()[0]["name"].as_str(), b.crews.crews()[0]["builtIn"].as_bool(), b.crews.crews().len()), (Some("Hospital"), Some(false), 4));
    b.crews.delete("hospital").unwrap();
    assert!(b.crews.delete("Developer").is_err() && b.crews.crews().len() == 3);
}

#[test]
fn agents_reach_only_their_own_runs() {
    let b = bench(json!({"a": [{"sleep": 0.3}]}));
    let op = |v: Value, caller: &str| b.crews.agent_op(&v.to_string(), caller, None);
    assert!(op(json!({"op": "list_crews", "guide": true}), "sid-a")["guide"].as_str().unwrap().contains("kind check"));
    assert_eq!(op(json!({"op": "list_crews"}), "sid-a")["crews"].as_array().unwrap().len(), 3);
    assert!(op(json!({"op": "list_crews"}), "")["error"].as_str().unwrap().starts_with("UNVERIFIED_CALLER"));
    let c = crew(json!([step("a", "hand", &[], &[])]));
    assert_eq!(op(json!({"op": "save_crew", "crew": c}), "sid-a")["ok"], true);
    let mut own = c.clone();
    own["name"] = json!("developer");
    assert!(op(json!({"op": "save_crew", "crew": own}), "sid-a")["error"].as_str().unwrap().contains("Muya's own crews"));
    let r = op(json!({"op": "run_crew", "name": "Test Crew", "goal": "g", "cwd": b.cwd()}), "sid-a");
    let id = r["run"]["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    for o in ["read_crew_run", "continue_crew_run", "stop_crew_run"] {
        assert!(op(json!({"op": o, "run": id, "text": "x"}), "sid-b")["error"].as_str().unwrap().starts_with("FORBIDDEN"), "{o}");
    }
    assert_eq!(op(json!({"op": "read_crew_run"}), "sid-b")["runs"], json!([]));
    assert_eq!(op(json!({"op": "read_crew_run", "run": id, "waitSeconds": 10}), "sid-a")["run"]["state"], "done");
    for (cwd, why) in [("work", "full path"), ("/no/such/folder", "does not exist")] {
        assert!(op(json!({"op": "run_crew", "name": "Test crew", "goal": "g", "cwd": cwd}), "sid-a")["error"].as_str().unwrap().contains(why));
    }
}

#[test]
fn a_run_that_stops_leaves_no_agent_open() {
    let b = bench(json!({"a": [{"reply": "I think it is fine."}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    b.ends(&id, "needsYou");
    let end = Instant::now() + Duration::from_secs(5);
    while b.agents.list(Who::Operator).iter().any(|a| a["state"] != "closed") {
        assert!(Instant::now() < end, "{:#?}", b.agents.list(Who::Operator));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn what_is_said_without_a_question_reaches_the_rest_of_the_run() {
    let b = bench(json!({}));
    let mut c = crew(json!([step("a", "hand", &[], &[]), step("b", "hand", &["a"], &[])]));
    c["limits"] = json!({"turns": 1});
    let id = b.run(c, &[]);
    b.ends(&id, "needsYou");
    b.crews.go_on(A, &id, "", "Use blue").unwrap();
    b.ends(&id, "done");
    assert!(b.starts("b")[0]["prompt"].as_str().unwrap().contains("Use blue"));
}

#[test]
fn a_left_out_step_does_not_loosen_the_order_of_the_others() {
    let b = bench(json!({"a": [{"sleep": 0.3}], "check": [passed()]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &["a"]), step("b", "hand", &["a"], &["b"]), check(&["b"])])), &["a", "check"]);
    b.ends(&id, "done");
    assert_eq!(b.together(), 1);
    assert!(b.starts("check")[0]["prompt"].as_str().unwrap().contains("[a] Do a"));
}

#[test]
fn an_item_sent_back_waits_until_no_other_check_looks_at_it() {
    let b = bench(json!({"check": [failed("a"), passed()], "slow": [{"sleep": 0.5, "reply": passed()["reply"]}]}));
    let mut slow = check(&["a"]);
    slow["id"] = json!("slow");
    let id = b.run(crew(json!([step("a", "hand", &[], &["a"]), check(&["a"]), slow])), &[]);
    b.ends(&id, "done");
    let order: Vec<String> = b.log().iter().map(|l| format!("{} {}", l["at"].as_str().unwrap(), l["item"].as_str().unwrap())).collect();
    let again = order.iter().enumerate().filter(|(_, l)| *l == "start a").nth(1).unwrap().0;
    assert!(order.iter().position(|l| l == "end slow").unwrap() < again, "{order:?}");
    // The slow one passed what was changed afterwards, so it looks again.
    assert_eq!((b.starts("a").len(), b.starts("check").len(), b.starts("slow").len()), (2, 2, 2));
}

#[test]
fn a_run_without_room_waits_quietly_and_a_stop_costs_no_try() {
    let b = bench(json!({"a": [{"sleep": 30}, {}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    b.until(&id, "a at work", |_| b.starts("a").len() == 1);
    b.crews.stop(A, &id).unwrap();
    while b.agents.list(Who::Operator).iter().any(|a| a["state"] != "closed") {
        std::thread::sleep(Duration::from_millis(10));
    }
    let taken: Vec<Value> = (0..6).map(|n| b.agents.start(Who::Operator, serde_json::from_value(json!({"name": format!("x{n}"), "task": "Your item: X (a)\n", "cwd": b.cwd()})).unwrap()).unwrap()).collect();
    b.crews.go_on(A, &id, "", "").unwrap();
    let file = b.dir.path().join("crew-runs.json");
    let written = || std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&file).unwrap());
    let quiet = (0..15).any(|_| {
        let before = written();
        std::thread::sleep(Duration::from_millis(300));
        before == written()
    });
    assert!(quiet, "nothing changed, so nothing is written");
    for t in taken {
        b.agents.stop(Who::Operator, t["id"].as_str().unwrap(), true).unwrap();
    }
    assert_eq!(item(&b.ends(&id, "done"), "a")["tries"], 1);
}

#[test]
fn a_check_that_does_not_pass_never_ends_a_run_as_done() {
    // Alone, with no item it could send back.
    let b = bench(json!({"check": [{"reply": {"status": "done", "summary": "The export button is missing", "passed": false}}]}));
    let c = crew(json!([step("a", "hand", &[], &[]), check(&["a"])]));
    let id = b.run(c.clone(), &["check"]);
    let r = b.ends(&id, "needsYou");
    assert!(item(&r, "check")["reason"].as_str().unwrap().contains("The export button is missing"), "{r:#}");
    // With items it has to name one, says so in time, and needs evidence for a pass.
    let no = |v: Value| json!({"reply": v});
    let b = bench(json!({"check": [
        no(json!({"status": "done", "summary": "ok", "failed": []})), no(json!({"status": "done", "summary": "no export", "passed": false, "failed": []})), no(json!({"status": "done", "summary": "ok", "passed": true, "failed": []}))]}));
    let id = b.run(c, &[]);
    let r = b.ends(&id, "needsYou");
    let p: Vec<String> = b.starts("check").iter().map(|s| s["prompt"].as_str().unwrap().to_string()).collect();
    assert!(p[0].contains("closest to it") && p[1].contains("`passed` is missing") && p[2].contains("closest to it"), "{p:#?}");
    assert!(item(&r, "check")["reason"].as_str().unwrap().contains("evidence"), "{r:#}");
}

fn git(dir: &str, args: &[&str]) {
    let a = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    assert!(std::process::Command::new("/usr/bin/git").current_dir(dir).args(a).args(args).status().unwrap().success());
}

#[test]
fn a_check_that_changed_the_work_does_not_count() {
    let mut fixes = passed();
    fixes["write"] = json!("a.txt");
    let c = crew(json!([step("a", "hand", &[], &["a.txt"]), check(&["a"])]));
    let repo = |b: &Bench| {
        std::fs::write(format!("{}/a.txt", b.cwd()), "one\n").unwrap();
        git(&b.cwd(), &["init", "-q"]);
        git(&b.cwd(), &["add", "."]);
        git(&b.cwd(), &["commit", "-qm", "start"]);
    };
    let b = bench(json!({"check": [fixes, passed()]}));
    repo(&b);
    let r = b.ends(&b.run(c.clone(), &[]), "done");
    let s = b.starts("check");
    assert_eq!(s.len(), 2, "{r:#}");
    assert!(s[1]["prompt"].as_str().unwrap().contains("a.txt changed while") && s[0]["sid"] != s[1]["sid"]);
    assert_eq!(r["note"], "");
    // What every check changes comes from running the checks. It is said, and holds nothing up.
    let b = bench(json!({"check": [fixes]}));
    repo(&b);
    let r = b.ends(&b.run(c, &[]), "done");
    assert_eq!(b.starts("check").len(), 2);
    assert!(r["note"].as_str().unwrap().contains("a.txt"), "{r:#}");
}

#[test]
fn an_agent_replaces_only_the_crew_it_wrote_itself() {
    let b = bench(json!({}));
    let mut c = crew(json!([step("a", "hand", &[], &[])]));
    let save = |c: &Value, who: &str| b.crews.agent_op(&json!({"op": "save_crew", "crew": c}).to_string(), who, None);
    assert_eq!((save(&c, "sid-a")["ok"].clone(), save(&c, "sid-a")["ok"].clone()), (json!(true), json!(true)));
    c["members"][1]["tools"] = json!(["ssh"]);
    let e = save(&c, "sid-b");
    assert!(e["error"].as_str().unwrap_or_default().contains("another name"), "{e}");
    assert_eq!((b.crews.crews()[0]["by"].as_str(), b.crews.crews()[0]["members"][1]["tools"].clone()), (Some("sid-a"), Value::Null));
    // What the operator saved is theirs from then on.
    b.crews.save(serde_json::from_value(c.clone()).unwrap()).unwrap();
    assert!(save(&c, "sid-a")["error"].is_string());
    // It is still so after a restart.
    let (_, again) = open(b.dir.path(), &b.full, 6);
    assert!(again.agent_op(&json!({"op": "save_crew", "crew": c}).to_string(), "sid-a", None)["error"].is_string());
}

#[test]
fn a_new_crew_does_not_take_the_place_of_another() {
    let old = crew(json!([step("a", "hand", &[], &[])]));
    let mut new = old.clone();
    new["description"] = json!("new");
    let mut named = new.clone();
    named["name"] = json!("Second");
    let b = bench(json!({"write": [{"reply": {"status": "done", "summary": "x", "crew": new}}, {"reply": {"status": "done", "summary": "x", "crew": named}}, {"reply": {"status": "done", "summary": "x", "crew": new}}]}));
    b.crews.save(serde_json::from_value(old).unwrap()).unwrap();
    let ends = |v: Value| {
        let end = Instant::now() + Duration::from_secs(20);
        while b.crews.view(Who::Operator, v["id"].as_str().unwrap()).unwrap()["state"] != "done" {
            assert!(Instant::now() < end, "{:#?}", b.crews.runs(Who::Operator));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    ends(b.crews.build("Another one", "").unwrap());
    let all = || b.crews.crews().iter().take(2).map(|c| format!("{}:{}", c["name"].as_str().unwrap(), c["description"].as_str().unwrap())).collect::<Vec<_>>();
    assert_eq!(all(), ["Test crew:", "Second:new"]);
    ends(b.crews.build("Shorter", "Test crew").unwrap());
    assert_eq!(all(), ["Test crew:new", "Second:new"]);
}

#[test]
fn a_long_todo_still_fits_into_its_check() {
    let ids: Vec<String> = (0..29).map(|n| format!("s{n}")).collect();
    let long = |s: &str| s.repeat(1000 / s.len());
    let mut steps: Vec<Value> = ids.iter().map(|i| { let mut s = step(i, "hand", &[], &[i]); s["task"] = json!("work ".repeat(1500)); s["done"] = json!([long("one "), long("two "), long("six "), long("ten ")]); s }).collect();
    steps.push(check(&ids.iter().map(String::as_str).collect::<Vec<_>>()));
    let mut script = serde_json::Map::new();
    for i in &ids {
        script.insert(i.clone(), json!([{"reply": {"status": "done", "summary": "said ".repeat(1000), "proof": ["1", "2", "3", "4"]}}]));
    }
    script.insert("check".into(), json!([passed()]));
    let b = bench(Value::Object(script));
    let mut c = crew(json!(steps));
    c["limits"] = json!({"parallel": 5});
    b.ends(&b.run(c, &[]), "done");
    let p = b.starts("check")[0]["prompt"].as_str().unwrap().to_string();
    assert!(p.contains("[s0]") && p.contains("[s28]") && p.len() < 256 * 1024, "{}", p.len());
}

#[test]
fn an_open_question_outlives_many_later_runs() {
    let b = bench(json!({"a": [{"reply": {"status": "blocked", "question": "Red or blue?"}}, {}]}));
    let c = crew(json!([step("a", "hand", &[], &[])]));
    let asks = b.run(c.clone(), &[]);
    b.ends(&asks, "needsYou");
    for _ in 0..31 {
        b.ends(&b.run(c.clone(), &[]), "done");
    }
    assert_eq!(b.crews.view(A, &asks).unwrap()["state"], "needsYou");
    assert_eq!(b.crews.runs(A).len(), 30);
}

#[test]
fn an_agent_stopped_by_hand_does_not_start_again_by_itself() {
    let b = bench(json!({"a": [{"sleep": 30}, {}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    let r = b.until(&id, "a at work", |r| item(r, "a")["agent"] != "" && b.starts("a").len() == 1);
    b.agents.stop(Who::Operator, item(&r, "a")["agent"].as_str().unwrap(), false).unwrap();
    let r = b.ends(&id, "needsYou");
    assert_eq!((item(&r, "a")["state"].as_str(), b.starts("a").len()), (Some("blocked"), 1), "{r:#}");
    b.crews.go_on(A, &id, "a", "Use blue").unwrap();
    b.ends(&id, "done");
    assert!(b.starts("a")[1]["prompt"].as_str().unwrap().contains("Use blue"));
}

#[test]
fn an_answer_may_be_long_and_may_talk_about_blocks() {
    let long = format!("{}\n```json\n{}\n```", "I looked at this. ".repeat(6000), json!({"status": "done", "summary": "Wrote the ```json block and its ``` end", "proof": ["seen"]}));
    let b = bench(json!({"a": [{"reply": long}]}));
    let r = b.ends(&b.run(crew(json!([step("a", "hand", &[], &[])])), &[]), "done");
    assert_eq!((item(&r, "a")["tries"].as_u64(), item(&r, "a")["summary"].as_str()), (Some(1), Some("Wrote the ```json block and its ``` end")));
}

#[test]
fn an_agent_cannot_keep_a_failing_run_going_for_ever() {
    let b = bench(json!({"a": [{"reply": "I think it is fine."}]}));
    let mut c = crew(json!([step("a", "hand", &[], &[])]));
    c["limits"] = json!({"tries": 1});
    let id = b.run(c, &[]);
    for _ in 0..3 {
        b.ends(&id, "needsYou");
        b.crews.go_on(A, &id, "", "").unwrap();
    }
    b.ends(&id, "needsYou");
    let e = b.crews.go_on(A, &id, "", "").unwrap_err();
    assert!(e.contains("the operator"), "{e}");
    b.crews.go_on(Who::Operator, &id, "", "").unwrap();
    b.ends(&id, "needsYou");
    b.crews.go_on(A, &id, "", "").unwrap();
    b.ends(&id, "needsYou");
}

#[test]
fn a_run_that_waits_for_a_place_says_so() {
    let b = bench(json!({}));
    std::fs::write(b.dir.path().join("script.json"), json!({"x": [{"sleep": 30}]}).to_string()).unwrap();
    let taken: Vec<Value> = (0..6).map(|n| b.agents.start(Who::Operator, serde_json::from_value(json!({"name": format!("x{n}"), "task": "Your item: X (x)\n", "cwd": b.cwd()})).unwrap()).unwrap()).collect();
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    b.until(&id, "says why nothing happens", |r| r["state"] == "running" && r["note"].as_str().unwrap().contains("place"));
    for t in taken {
        b.agents.stop(Who::Operator, t["id"].as_str().unwrap(), true).unwrap();
    }
    assert_eq!(b.ends(&id, "done")["note"], "");
}

#[test]
fn a_check_and_work_on_the_same_files_take_turns_across_runs() {
    let mut look = passed();
    look["sleep"] = json!(0.4);
    let b = bench(json!({"check": [look], "c": [{"sleep": 0.4}]}));
    let one = b.run(crew(json!([step("a", "hand", &[], &["src"]), check(&["a"])])), &[]);
    b.until(&one, "the check at work", |_| b.starts("check").len() == 1);
    let mut other = crew(json!([step("c", "hand", &[], &["src/x"])]));
    other["name"] = json!("Other");
    let two = b.run(other.clone(), &[]);
    b.ends(&one, "done");
    b.ends(&two, "done");
    assert_eq!(b.together(), 1);
    // The other way round.
    let two = b.run(other, &[]);
    b.until(&two, "c at work", |_| b.starts("c").len() == 2);
    let one = b.run(crew(json!([step("a", "hand", &[], &["src"]), check(&["a"])])), &["check"]);
    b.ends(&one, "done");
    b.ends(&two, "done");
    assert_eq!(b.together(), 1);
}

#[test]
fn nobody_gets_files_that_a_leaving_agent_may_still_write() {
    let b = bench(json!({"a": [{"sleep": 30, "stubborn": 0.6}]}));
    let one = b.run(crew(json!([step("a", "hand", &[], &["src"])])), &[]);
    b.until(&one, "a at work", |r| item(r, "a")["agent"] != "" && b.starts("a").len() == 1);
    b.crews.stop(A, &one).unwrap();
    let mut other = crew(json!([step("b", "hand", &[], &["src"])]));
    other["name"] = json!("Other");
    b.ends(&b.run(other, &[]), "done");
    assert_eq!(b.together(), 1, "{:?}", b.log().iter().map(|l| format!("{} {}", l["at"], l["item"])).collect::<Vec<_>>());
}

#[test]
fn a_crash_counts_as_a_try_and_someone_new_goes_on() {
    let b = bench(json!({"a": [{"error": "API Error: overloaded"}, {}]}));
    let r = b.ends(&b.run(crew(json!([step("a", "hand", &[], &[])])), &[]), "done");
    let s = b.starts("a");
    assert_eq!((item(&r, "a")["tries"].as_u64(), s.len()), (Some(2), 2));
    assert!(s[1]["prompt"].as_str().unwrap().contains("API Error: overloaded") && s[0]["sid"] != s[1]["sid"]);
}

#[test]
fn a_run_keeps_to_its_own_number_at_once() {
    let slow = json!([{"sleep": 0.2}]);
    for most in [1, 2] {
        let b = bench(json!({"a": slow, "b": slow, "c": slow}));
        let mut c = crew(json!([step("a", "hand", &[], &["a"]), step("b", "hand", &[], &["b"]), step("c", "hand", &[], &["c"])]));
        c["limits"] = json!({"parallel": most});
        b.ends(&b.run(c, &[]), "done");
        assert_eq!(b.together(), most);
    }
}

#[test]
fn an_agent_answers_and_stops_its_run_and_a_background_agent_does_nothing() {
    let b = bench(json!({"a": [{"reply": {"status": "blocked", "question": "Red or blue?"}}, {"sleep": 30}]}));
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    b.ends(&id, "needsYou");
    let op = |v: Value, pid: Option<i32>| b.crews.agent_op(&v.to_string(), "sid-a", pid);
    assert_eq!(op(json!({"op": "continue_crew_run", "run": id, "item": "a", "text": "Blue"}), None)["run"]["state"], "running");
    b.until(&id, "a again", |_| b.starts("a").len() == 2);
    let pid = b.starts("a")[1]["pid"].as_i64().unwrap() as i32;
    for o in crew_run::OPS {
        let e = op(json!({"op": o, "run": id, "name": "Test crew", "goal": "g", "cwd": b.cwd()}), Some(pid));
        assert!(e["error"].as_str().unwrap_or_default().starts_with("FORBIDDEN"), "{o}: {e}");
    }
    assert_eq!(op(json!({"op": "stop_crew_run", "run": id}), None)["run"]["state"], "stopped");
    for f in ["crews.json", "crew-runs.json"] {
        assert_eq!(std::fs::metadata(b.dir.path().join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
    }
}

#[test]
fn an_item_that_takes_too_long_is_stopped_and_tried_again() {
    let b = bench_with(json!({"a": [{"sleep": 30, "stubborn": 0.3}, {}]}), |d| crew_run::Config { minute: Duration::from_secs(3), ..quick(d) });
    let mut c = crew(json!([step("a", "hand", &[], &[])]));
    c["limits"] = json!({"minutes": 1});
    let r = b.ends(&b.run(c, &[]), "done");
    assert_eq!((item(&r, "a")["tries"].as_u64(), b.together()), (Some(2), 1));
    assert!(b.starts("a")[1]["prompt"].as_str().unwrap().contains("longer than 1 minutes"));
}

#[test]
fn a_plan_that_stays_used_up_ends_the_wait() {
    let b = bench_with(json!({}), |d| crew_run::Config { longest: Duration::from_millis(400), ..quick(d) });
    b.full.store(true, Ordering::Relaxed);
    let id = b.run(crew(json!([step("a", "hand", &[], &[])])), &[]);
    assert!(b.ends(&id, "needsYou")["note"].as_str().unwrap().contains("used up"));
    b.full.store(false, Ordering::Relaxed);
    b.crews.go_on(A, &id, "", "").unwrap();
    b.ends(&id, "done");
}

/// docs/prd-background-agent-notify.md AC-24
#[test]
fn a_question_that_nobody_answers_is_told_again_a_few_times() {
    use muya_core::background::notice::{Change, OwnerTab};
    let b = bench_with(json!({"a": [{"reply": {"status": "blocked", "question": "Which?"}}, {}]}), |d| crew_run::Config { remind: Duration::from_millis(300), ..quick(d) });
    let tab = OwnerTab { tab: "t".into(), program: "claude".into(), pid: 5, started: 1, conversation: "c".into() };
    let c = crew(json!([step("a", "hand", &[], &["a"])]));
    b.crews.save(serde_json::from_value(c.clone()).unwrap()).unwrap();
    let q = RunReq { name: c["name"].as_str().unwrap().into(), goal: "The goal".into(), cwd: b.cwd(), owner_tab: Some(tab), ..Default::default() };
    let id = b.crews.run(A, q).unwrap()["id"].as_str().unwrap().to_string();
    b.ends(&id, "needsYou");
    let mut seen = vec![];
    let end = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < end {
        for n in b.crews.notices() {
            seen.push(n.due.since_ms);
            assert!(b.crews.change_notice(&n.id, n.due.since_ms, Change::Ended));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen.len(), 4, "the question and three reminders: {seen:?}");
    assert!(seen.windows(2).all(|w| w[1] - w[0] >= 290), "{seen:?}");
}

#[test]
fn the_mac_stays_awake_only_while_a_run_works() {
    let b = bench_with(json!({"a": [{"sleep": 0.5}, {"reply": {"status": "blocked", "question": "?"}}]}), |d| {
        std::fs::write(d.join("awake"), "#!/bin/sh\necho $$ \"$@\" >> \"$0.log\"\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(d.join("awake"), std::fs::Permissions::from_mode(0o755)).unwrap();
        crew_run::Config { awake: Some(d.join("awake")), ..quick(d) }
    });
    let log = || std::fs::read_to_string(b.dir.path().join("awake.log")).unwrap_or_default();
    let alive = || log().lines().filter(|l| unsafe { libc::kill(l.split(' ').next().unwrap().parse().unwrap(), 0) } == 0).count();
    let gone = || {
        let end = Instant::now() + Duration::from_secs(5);
        while alive() > 0 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let c = crew(json!([step("a", "hand", &[], &[])]));
    let id = b.run(c.clone(), &[]);
    b.until(&id, "awake", |r| r["state"] == "running" && alive() == 1);
    assert!(log().contains(&format!("-i -w {}", std::process::id())), "{}", log());
    b.ends(&id, "done");
    gone();
    b.ends(&b.run(c, &[]), "needsYou");
    gone();
    assert_eq!(log().lines().count(), 2);
}

#[test]
fn a_look_at_the_files_never_hangs_and_leaves_the_home_folder_alone() {
    use muya_core::background::roles::files;
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    std::fs::create_dir_all(home.join("work")).unwrap();
    std::fs::write(home.join("work/a.txt"), "a").unwrap();
    let see = |p: &std::path::Path| files(&p.to_string_lossy(), Some(&home), |_| true).len();
    assert_eq!((see(&home.join("work")), see(&home), see(d.path())), (1, 0, 0), "macOS asks the user about the folders in there");

    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo.to_string_lossy(), &["init", "-q"]);
    assert!(std::process::Command::new("mkfifo").arg(d.path().join("pipe")).status().unwrap().success());
    std::os::unix::fs::symlink(d.path().join("pipe"), repo.join("link")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(files(&repo.to_string_lossy(), None, |_| true).len()));
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(1), "a link is not followed");
}

#[test]
fn a_check_is_also_caught_with_new_files_and_without_git() {
    let c = |files: &[&str]| crew(json!([step("a", "hand", &[], files), check(&["a"])]));
    for (write, with_git, files, looks) in [("a.txt", false, vec!["a.txt"], 2), ("new.txt", true, vec![], 2), ("new.txt", false, vec![], 2), ("other.txt", false, vec!["a.txt"], 1), ("ignored.log", true, vec![], 1)] {
        let mut fixes = passed();
        fixes["write"] = json!(write);
        let b = bench(json!({"check": [fixes, passed()]}));
        std::fs::write(format!("{}/a.txt", b.cwd()), "one\n").unwrap();
        if with_git {
            std::fs::write(format!("{}/.gitignore", b.cwd()), "*.log\n").unwrap();
            git(&b.cwd(), &["init", "-q"]);
        }
        let r = b.ends(&b.run(c(&files), &[]), "done");
        assert_eq!(b.starts("check").len(), looks, "{write} {with_git} {files:?}: {r:#}");
    }
}
