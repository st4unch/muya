//! Held calls of background agents at a locked Password Store (docs/prd-agent-reach.md AC14-AC18, AC27, AC31): a real
//! manager with a stand-in `claude` that never ends its turn, and calls made as that agent's process.
use super::*;
use crate::background::claude::Spec;
use crate::background::crew_run::{self, Crews, RunReq};
use crate::background::manager::{self, Manager, StartReq, Who};
use crate::background::roles::Ready;
use crate::background::worker::Engine;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Reads its messages and never answers. It notes its pid and, when `dial` appears, asks the broker itself, and hangs up
/// when `hangup` appears.
const FAKE: &str = r#"#!/usr/bin/python3 -I
import json, os, socket, sys, threading, time
d = os.path.dirname(os.path.abspath(__file__))
open(d + "/pids", "a").write("%d\n" % os.getpid())
pi = "--mode" in sys.argv
trace = d + "/trace-" + str(os.getpid())
open(trace, "a").write(json.dumps(sys.argv[1:]) + "\n")
if pi:
    print(json.dumps({"type": "extension_ui_request", "method": "setStatus", "statusKey": "muya-gate", "statusText": "ready"}), flush=True)
def dial():
    while not os.path.exists(d + "/dial"): time.sleep(0.02)
    s = socket.socket(socket.AF_UNIX); s.connect(d + "/b.sock")
    s.sendall(open(d + "/dial").read().encode() + b"\n")
    while not os.path.exists(d + "/hangup"): time.sleep(0.02)
    s.close()
threading.Thread(target=dial, daemon=True).start()
for line in sys.stdin:
    v = json.loads(line)
    open(trace, "a").write(json.dumps(v) + "\n")
    if v["type"] == "user": print(json.dumps({"type": "user", "isReplay": True, "uuid": v["uuid"]}), flush=True)
    if v["type"] == "prompt":
        print(json.dumps({"type": "response", "command": "prompt", "id": v["id"], "success": True, "data": {"disposition": "started"}}), flush=True)
    if v["type"] in ("control_request", "abort") and os.path.exists(d + "/finish-interrupt"):
        print(json.dumps({"type": "agent_settled"} if pi else {"type": "result", "subtype": "interrupted"}), flush=True)
"#;

#[derive(Default)]
struct Host {
    broker: BrokerState,
    ssh: crate::agent_ssh::AgentSshStore,
    agents: Option<Arc<Manager>>,
    unlocked: AtomicBool,
    /// The store locks again the moment the repeated call asks it.
    relock: AtomicBool,
    told: StdMutex<Vec<Value>>,
}

impl BrokerHost for Host {
    fn broker(&self) -> &BrokerState { &self.broker }
    fn agent_ssh(&self) -> &crate::agent_ssh::AgentSshStore { &self.ssh }
    fn background(&self) -> Option<&Arc<Manager>> { self.agents.as_ref() }
    fn emit(&self, event: &str, payload: Value) -> Result<(), String> {
        if event == waits::EVENT {
            self.told.lock().unwrap().push(payload);
        }
        Ok(())
    }
    fn vault_is_unlocked(&self) -> bool { self.unlocked.load(Ordering::SeqCst) }
    fn vault_list_meta(&self) -> Result<Vec<SecretMeta>, String> {
        if self.relock.swap(false, Ordering::SeqCst) {
            self.unlocked.store(false, Ordering::SeqCst);
        }
        if !self.vault_is_unlocked() {
            return Err("locked".into());
        }
        Ok(vec![SecretMeta { label: "token".into(), description: String::new(), secret_kind: "api_key".into(), group: String::new() }])
    }
    fn vault_add_credential(&self, _: String, _: String, _: String, _: String) -> Result<SecretMeta, String> { Err("n/a".into()) }
    fn vault_secret_for_ref(&self, _: &str) -> Result<Zeroizing<String>, String> {
        self.vault_list_meta().map(|_| Zeroizing::new("example-value-123".into()))
    }
    fn vault_edit_credential(&self, _: &str, _: SecretEdit) -> Result<SecretMeta, String> { Err("n/a".into()) }
    async fn cyberark_password(&self, _: &str) -> Result<Zeroizing<String>, String> { Err("n/a".into()) }
    async fn schedule_op(&self, _: String, _: Option<String>, _: Option<Value>, _: Option<bool>, _: Option<usize>) -> Result<Value, String> { Err("n/a".into()) }
    async fn bridge_handle(&self, _: &str, _: &Value, _: &str) -> Value { json!({}) }
    fn list_agent_sessions_fresh(_: Option<bool>) -> Result<Vec<AgentSession>, String> { Ok(vec![]) }
    fn read_transcript_tail(_: &str, _: &str, _: usize, _: Option<&str>) -> Result<String, String> { Err("n/a".into()) }
}

/// A server that counts the requests that reach it; with `answers` false it reads them and hangs up.
fn server(answers: bool) -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut buf = [0; 4096];
            let _ = c.read(&mut buf);
            count.fetch_add(1, Ordering::SeqCst);
            if answers {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi");
            }
        }
    });
    (url, hits)
}

struct Bench {
    dir: tempfile::TempDir,
    host: Arc<Host>,
    agents: Arc<Manager>,
}

fn bench() -> Bench {
    let dir = tempfile::Builder::new().prefix("mw").tempdir_in("/tmp").unwrap();
    bench_in(dir)
}

fn bench_in(dir: tempfile::TempDir) -> Bench {
    let bin = dir.path().join("claude");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(dir.path().join("work")).unwrap();
    let bin = bin.to_string_lossy().into_owned();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let pi = crate::background::pi_setup::PiHome::new(&state);
    let scratch = dir.path().to_path_buf();
    let agents = Manager::open(
        manager::Config {
            ready: Box::new(|e| if e == "pi" { Ready::No } else { Ready::Yes }),
            make_spec: Box::new(move |w| {
                assert!(w.tools, "both engines start the sidecar even without a group");
                let pause = scratch.join("hold-prepare");
                if pause.exists() {
                    std::fs::write(scratch.join("preparing"), "").unwrap();
                    until("release the engine preparation", || !pause.exists());
                }
                if w.engine == "pi" {
                    return Ok(Box::new(crate::background::pi::Spec {
                        access: None, tools: w.tools, command: vec![bin.clone()], home: pi.clone(), cwd: w.cwd.clone(),
                        env: vec![], model: w.model.clone(), project_rules: false, permission: w.permission,
                        role_text: w.role_text.clone(), files: w.files, thinking: w.thinking.clone(), gate_limit: Duration::from_secs(10),
                    }));
                }
                let spec = Spec { bin: bin.clone(), muya: None, cwd: w.cwd.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: w.model.clone(), project_rules: w.project_rules, permission: w.permission, role_text: w.role_text.clone(), files: w.files };
                Ok(Box::new(spec) as Box<dyn Engine>)
            }),
            ..manager::Config::standard(&state)
        },
        || {},
    );
    let host = Arc::new(Host { agents: Some(agents.clone()), ..Default::default() });
    Bench { dir, host, agents }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(std::time::Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

impl Bench {
    fn pids(&self) -> Vec<i32> {
        std::fs::read_to_string(self.dir.path().join("pids")).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).collect()
    }

    /// The id and the process of a new agent that is at work.
    fn agent(&self) -> (String, i32) {
        self.start_agent(StartReq { tools: Some(vec!["secrets".into()]), ..Default::default() })
    }

    fn start_agent(&self, q: StartReq) -> (String, i32) {
        let n = self.pids().len();
        let cwd = self.dir.path().join("work").to_string_lossy().into_owned();
        let q = StartReq { name: format!("a{n}"), task: "work".into(), cwd, ..q };
        let id = self.agents.start(Who::Operator, q).unwrap()["id"].as_str().unwrap().to_string();
        until("the engine is there", || self.pids().len() > n);
        (id, self.pids()[n])
    }

    fn view(&self, id: &str) -> Value {
        self.agents.view(Who::Operator, id).unwrap()
    }

    fn unlock(&self) {
        self.host.unlocked.store(true, Ordering::SeqCst);
    }

    /// An `http_request` with a stored value, made by the process `pid`.
    fn call(&self, pid: i32, url: &str) -> tokio::task::JoinHandle<Value> {
        let (host, line) = (self.host.clone(), json!({"op": "http_request", "url": url, "headers": {"x-token": "{{muya-secret:token}}"}}).to_string());
        tokio::spawn(async move { serde_json::from_str(&handle_request_from(&*host, &line, Some(pid)).await).unwrap() })
    }

    async fn waits(&self, id: &str) {
        for _ in 0..500 {
            if self.view(id)["waitsFor"]["kind"] == "store" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never waited: {}", self.view(id));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_call_is_sent_once_after_the_unlock() {
    let (b, (url, hits)) = (bench(), server(true));
    let (id, pid) = b.agent();
    let session = b.view(&id)["sessionId"].clone();
    let call = b.call(pid, &url);
    b.waits(&id).await;
    let v = b.view(&id);
    assert_eq!((v["state"].as_str(), v["waitsFor"]["more"].as_u64()), (Some("waiting"), Some(0)));
    assert!(v["waitsFor"]["sinceMs"].as_u64().unwrap() > 0);
    assert_eq!(b.agents.list(Who::Operator)[0]["waitsFor"]["kind"], "store", "the app reads it from the list");
    settle().await;
    assert!(!call.is_finished() && hits.load(Ordering::SeqCst) == 0);
    b.unlock();
    let reply = call.await.unwrap();
    assert_eq!((reply["ok"].as_bool(), reply["body"].as_str()), (Some(true), Some("hi")), "{reply}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let v = b.view(&id);
    assert!(v.get("waitsFor").is_none() && v["state"] == "working" && v["sessionId"] == session, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_agents_are_told_once_and_again_after_an_unlock() {
    let (b, (url, hits)) = (bench(), server(true));
    let agents: Vec<_> = (0..3).map(|_| b.agent()).collect();
    let mut calls = vec![];
    for (id, pid) in &agents {
        calls.push(b.call(*pid, &url));
        b.waits(id).await;
    }
    settle().await;
    assert_eq!(*b.host.told.lock().unwrap(), [json!({"agents": 1})]);
    b.unlock();
    for c in calls.drain(..) {
        assert_eq!(c.await.unwrap()["ok"], true);
    }
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    b.host.unlocked.store(false, Ordering::SeqCst);
    let again = b.call(agents[0].1, &url);
    b.waits(&agents[0].0).await;
    settle().await;
    assert_eq!(b.host.told.lock().unwrap().len(), 2);
    again.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_or_a_close_ends_the_wait_and_nothing_is_sent() {
    let (b, (url, hits)) = (bench(), server(true));
    for close in [false, true] {
        let (id, pid) = b.agent();
        let call = b.call(pid, &url);
        b.waits(&id).await;
        b.agents.stop(Who::Operator, &id, close).unwrap();
        // At the same time as the stop: the stop was first.
        b.unlock();
        let reply = call.await.unwrap();
        assert!(reply["ok"] == false && reply["error"].as_str().unwrap().contains("Nothing was sent"), "{reply}");
        assert!(b.view(&id).get("waitsFor").is_none());
        b.host.unlocked.store(false, Ordering::SeqCst);
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn at_the_limit_the_agent_is_failed_with_the_reason() {
    let (b, (url, hits)) = (bench(), server(true));
    b.agents.set_store_wait(Duration::from_millis(500));
    let (id, pid) = b.agent();
    let reply = b.call(pid, &url).await.unwrap();
    assert_eq!((reply["kind"].as_str(), reply["error"].as_str()), (Some("vault_locked"), Some(waits::STAYED_LOCKED)), "{reply}");
    until("failed", || b.view(&id)["state"] == "failed");
    settle().await;
    let v = b.view(&id);
    assert!(v["state"] == "failed" && v["error"] == waits::STAYED_LOCKED && v.get("waitsFor").is_none(), "{v}");
    b.unlock();
    settle().await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_failed_after_it_was_sent_is_not_repeated() {
    let (b, (url, hits)) = (bench(), server(false));
    let (id, pid) = b.agent();
    let call = b.call(pid, &url);
    b.waits(&id).await;
    b.unlock();
    let reply = call.await.unwrap();
    assert!(reply["ok"] == false && reply["error"].as_str().unwrap().contains("request failed"), "{reply}");
    assert_eq!(b.call(pid, &url).await.unwrap()["ok"], false);
    settle().await;
    assert_eq!(hits.load(Ordering::SeqCst), 2, "one each");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_that_finds_the_store_locked_again_waits_again() {
    let (b, (url, hits)) = (bench(), server(true));
    let (id, pid) = b.agent();
    let call = b.call(pid, &url);
    b.waits(&id).await;
    let since = b.view(&id)["waitsFor"]["sinceMs"].clone();
    b.host.relock.store(true, Ordering::SeqCst);
    b.unlock();
    until("locked again", || !b.host.vault_is_unlocked());
    b.waits(&id).await;
    assert_eq!(b.view(&id)["waitsFor"]["sinceMs"], since, "the same wait, inside the same limit");
    b.unlock();
    assert_eq!(call.await.unwrap()["ok"], true);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tab_gets_todays_text_at_once() {
    let b = bench();
    let line = json!({"op": "get_secret", "name": "token"}).to_string();
    let reply: Value = serde_json::from_str(&handle_request_from(&*b.host, &line, None).await).unwrap();
    assert_eq!(reply, json!({"ok": false, "error": crate::credstore::LOCKED_MSG}));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_goes_away_cancels_its_call() {
    let (b, (url, hits)) = (bench(), server(true));
    let listener = UnixListener::bind(b.dir.path().join("b.sock")).unwrap();
    let host = b.host.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        serve_connection(stream, host).await;
    });
    let (id, _) = b.agent();
    let line = json!({"op": "http_request", "url": url, "headers": {"x-token": "{{muya-secret:token}}"}});
    std::fs::write(b.dir.path().join("dial.part"), line.to_string()).unwrap();
    std::fs::rename(b.dir.path().join("dial.part"), b.dir.path().join("dial")).unwrap();
    b.waits(&id).await;
    std::fs::write(b.dir.path().join("hangup"), "").unwrap();
    for _ in 0..500 {
        if b.view(&id).get("waitsFor").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(b.view(&id).get("waitsFor").is_none());
    b.unlock();
    settle().await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crew_item_that_waited_to_the_limit_keeps_its_try_and_needs_the_operator() {
    let (b, (url, hits)) = (bench(), server(true));
    b.agents.set_store_wait(Duration::from_secs(8));
    // The item may take less than the store wait: without the waiting time taken off, the item would be late first.
    let cfg = crew_run::Config { every: Duration::from_millis(20), awake: None, minute: Duration::from_secs(6), ..crew_run::Config::standard(b.dir.path()) };
    let crews = Crews::open(cfg, b.agents.clone(), || {});
    let crew = json!({"name": "Test crew", "limits": {"turns": 1, "tries": 1, "minutes": 1},
        "members": [{"id": "hand", "files": "change", "does": "Works", "tools": ["secrets"]}],
        "steps": [{"id": "a", "title": "Do a", "member": "hand", "task": "Work", "done": ["It is there"]}]});
    crews.save(serde_json::from_value(crew).unwrap()).unwrap();
    let cwd = b.dir.path().join("work").to_string_lossy().into_owned();
    let run = crews.run(Who::Operator, RunReq { name: "Test crew".into(), goal: "The goal".into(), cwd, ..Default::default() }).unwrap()["id"].as_str().unwrap().to_string();
    until("the member works", || !b.pids().is_empty());
    let reply = b.call(b.pids()[0], &url).await.unwrap();
    assert_eq!(reply["error"], waits::STAYED_LOCKED, "{reply}");
    until("the run needs the operator", || crews.view(Who::Operator, &run).unwrap()["state"] == "needsYou");
    let v = crews.view(Who::Operator, &run).unwrap();
    let item = &v["items"][0];
    assert!(item["state"] == "blocked" && item["tries"] == 0 && v["turns"] == 0, "{v:#}");
    assert!(item["reason"].as_str().unwrap().starts_with(waits::STAYED_LOCKED), "{v:#}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

impl Bench {
    async fn as_peer(&self, pid: Option<i32>, req: Value) -> Value {
        serde_json::from_str(&handle_request_from(&*self.host, &req.to_string(), pid).await).unwrap()
    }

    fn ask_group(&self, pid: i32, group: &str) -> tokio::task::JoinHandle<Value> {
        let (host, line) = (self.host.clone(), json!({"op": REQUEST, "arguments": {
            "group": group, "reason": format!("  Read\t from\u{202e} example-value-123 {}", "é".repeat(210))
        }}).to_string());
        tokio::spawn(async move { serde_json::from_str(&handle_request_from(&*host, &line, Some(pid)).await).unwrap() })
    }

    fn decide(&self, agent: &str, card: &Value, allow: bool) -> Result<(), String> {
        self.agents.decide_tools(agent, card["group"].as_str().unwrap(), card["id"].as_str().unwrap(), card["hash"].as_str().unwrap(), allow)
    }

    fn trace(&self, pid: i32) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join(format!("trace-{pid}"))).unwrap_or_default()
            .lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

fn reach6_bench() -> Bench {
    bench_in(tempfile::Builder::new().prefix("reach6-").tempdir().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_both_engines_resume_once_after_other_calls_and_the_answer() {
    use crate::background::manager::Seat;
    use crate::background::roles::Files;
    for engine in ["claude", "pi"] {
        let b = reach6_bench();
        b.unlock();
        std::fs::write(b.dir.path().join("finish-interrupt"), "").unwrap();
        let seat = (engine == "pi").then(|| Seat { files: Files::Read, no_tools: true, ..Default::default() });
        let (id, pid) = b.start_agent(StartReq { engine: engine.into(), tools: Some(vec![]), seat, ..Default::default() });
        until("a conversation to resume", || b.view(&id)["hasHistory"] == true);
        let session = b.view(&id)["sessionId"].clone();
        assert_eq!(b.as_peer(Some(pid), json!({"op": "background_tools"})).await["tools"], json!([REQUEST]));
        assert_eq!(b.as_peer(None, json!({"op": REQUEST, "arguments": {"group": "mcp", "reason": "Read a ticket."}})).await["ok"], false);
        let ask = b.ask_group(pid, "mcp");
        until("the app can read the card", || b.view(&id)["toolRequest"].is_object());
        let card = b.view(&id)["toolRequest"].clone();
        assert_eq!(b.view(&id)["waitsFor"]["kind"], "tools");
        assert_eq!(card["agentId"], id);
        let reason = card["reason"].as_str().unwrap();
        assert!(reason.starts_with("Read from [redacted] ") && reason.chars().count() == 200, "{reason:?}");
        assert!(b.agents.decide_tools(&id, "ssh", card["id"].as_str().unwrap(), card["hash"].as_str().unwrap(), true).is_err());
        assert!(b.agents.decide_tools(&id, "mcp", card["id"].as_str().unwrap(), "wrong", true).is_err());
        assert!(b.agents.decide_tools(&id, "mcp", "wrong", card["hash"].as_str().unwrap(), true).is_err());
        assert!(b.decide("another-agent", &card, true).is_err());
        assert!(!ask.is_finished());
        let guest = b.agents.guest(pid).unwrap();
        let other_call = b.agents.track_tool_call(&guest).unwrap().unwrap();
        b.decide(&id, &card, true).unwrap();
        assert!(b.decide(&id, &card, false).is_err());
        let answer = ask.await.unwrap();
        assert_eq!(answer["message"], "Attached. Muya restarts you with these tools; end your turn.");
        assert_eq!(b.view(&id)["state"], "restarting");
        assert_eq!(b.as_peer(Some(pid), json!({"op": "background_tools"})).await["tools"], json!([REQUEST]));
        b.as_peer(Some(pid), json!({"op": "background_tools_received", "restartId": answer["restartId"]})).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!b.trace(pid).iter().any(|v| v["type"] == "abort" || v["type"] == "control_request"));
        drop(other_call);
        until("a resumed engine", || b.pids().len() == 2);
        let new_pid = b.pids()[1];
        until("the resumed prompt", || b.trace(new_pid).iter().any(|v| v["type"] == "user" || v["type"] == "prompt"));
        let trace = b.trace(new_pid);
        assert!(trace[0].as_array().unwrap().contains(&session), "must reuse the conversation");
        let prompt = "The tools mcp are attached now. Go on with your task.";
        assert_eq!(trace.iter().filter(|v| v["message"] == prompt || v["message"]["content"] == prompt).count(), 1);
        assert_eq!(b.view(&id)["sessionId"], session);
        assert_eq!(b.view(&id)["state"], "working");
        assert_eq!(b.view(&id)["requestedGroups"], json!(["mcp"]));
        assert!(b.agents.guest(new_pid).unwrap().allows("gw.search", || false).is_ok());
        if engine == "pi" {
            assert!(b.agents.guest(new_pid).unwrap().allows("gw.run", || false).is_err());
        }
        b.agents.stop(Who::Operator, &id, true).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_stop_and_close_win_before_and_after_approval() {
    for stage in 0..4 {
        let b = reach6_bench();
        if stage == 0 || stage == 3 {
            std::fs::write(b.dir.path().join("finish-interrupt"), "").unwrap();
        }
        let (id, pid) = b.start_agent(StartReq::default());
        until("a conversation to resume", || b.view(&id)["hasHistory"] == true);
        let session = b.view(&id)["sessionId"].clone();
        let ask = b.ask_group(pid, "ssh");
        until("the card", || b.view(&id)["toolRequest"].is_object());
        let card = b.view(&id)["toolRequest"].clone();
        let mut held = Some(ask);
        if stage > 0 {
            b.decide(&id, &card, true).unwrap();
            let answer = held.take().unwrap().await.unwrap();
            assert_eq!(answer["ok"], true);
            if stage >= 2 {
                if stage == 3 {
                    std::fs::write(b.dir.path().join("hold-prepare"), "").unwrap();
                }
                b.as_peer(Some(pid), json!({"op": "background_tools_received", "restartId": answer["restartId"]})).await;
                until("one interrupt", || b.trace(pid).iter().any(|v| v["type"] == "control_request"));
                if stage == 3 {
                    until("the old engine closed and the new one is being prepared", || b.dir.path().join("preparing").exists());
                }
            }
        }
        b.agents.stop(Who::Operator, &id, stage == 2).unwrap();
        if stage == 3 {
            std::fs::remove_file(b.dir.path().join("hold-prepare")).unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(b.decide(&id, &card, true).is_err());
        if let Some(ask) = held {
            assert_eq!(ask.await.unwrap()["code"], "cancelled");
        }
        until("closed or idle", || matches!(b.view(&id)["state"].as_str(), Some("closed" | "idle")));
        assert_eq!(b.view(&id)["sessionId"], session);
        assert_eq!(b.pids(), vec![pid]);
        b.agents.stop(Who::Operator, &id, true).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_refusal_timeout_and_daemon_reopen_leave_no_live_question() {
    let b = reach6_bench();
    let (id, pid) = b.start_agent(StartReq::default());
    let ask = b.ask_group(pid, "ssh");
    until("the card", || b.view(&id)["toolRequest"].is_object());
    b.decide(&id, &b.view(&id)["toolRequest"], false).unwrap();
    assert_eq!(ask.await.unwrap()["code"], "refused");
    assert_eq!(b.ask_group(pid, "ssh").await.unwrap()["code"], "not_available");
    b.agents.set_store_wait(Duration::from_millis(400));
    assert_eq!(b.ask_group(pid, "mcp").await.unwrap()["code"], "not_answered");
    assert!(b.view(&id).get("toolRequest").is_none());
    let ask = b.ask_group(pid, "skills");
    until("the third card", || b.view(&id)["toolRequest"].is_object());
    // Reopen a copy of the records without a pid, simulating a process already gone with its daemon.
    let reopened = tempfile::tempdir().unwrap();
    let cfg = manager::Config::standard(reopened.path());
    let mut records: Value = serde_json::from_slice(&std::fs::read(b.dir.path().join("state/background-agents.json")).unwrap()).unwrap();
    records[0].as_object_mut().unwrap().remove("pid");
    std::fs::write(&cfg.file, records.to_string()).unwrap();
    let after = Manager::open(cfg, || {}).view(Who::Operator, &id).unwrap();
    assert_eq!(after["state"], "closed");
    assert_eq!(after["toolAsks"], 3);
    assert_eq!(after["refusedGroups"], json!(["ssh"]));
    assert!(after.get("waitsFor").is_none() && after.get("toolRequest").is_none());
    b.agents.stop(Who::Operator, &id, true).unwrap();
    let _ = ask.await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_a_crew_restart_costs_no_try_and_expiration_gives_it_back() {
    let b = reach6_bench();
    std::fs::write(b.dir.path().join("finish-interrupt"), "").unwrap();
    let cfg = crew_run::Config { every: Duration::from_millis(20), awake: None, ..crew_run::Config::standard(b.dir.path()) };
    let crews = Crews::open(cfg, b.agents.clone(), || {});
    let crew = json!({"name": "Test crew", "limits": {"turns": 1, "tries": 1, "minutes": 1},
        "members": [{"id": "hand", "files": "change", "does": "Works", "tools": []}],
        "steps": [{"id": "a", "title": "Do a", "member": "hand", "task": "Work", "done": ["It is there"]}]});
    crews.save(serde_json::from_value(crew).unwrap()).unwrap();
    let cwd = b.dir.path().join("work").to_string_lossy().into_owned();
    let run = crews.run(Who::Operator, RunReq { name: "Test crew".into(), goal: "The goal".into(), cwd, ..Default::default() }).unwrap()["id"].as_str().unwrap().to_string();
    let crew_view = || crews.view(Who::Operator, &run).unwrap();
    until("the member works", || !b.pids().is_empty() && crew_view()["items"][0]["agent"].as_str().is_some_and(|a| !a.is_empty()));
    let id = crew_view()["items"][0]["agent"].as_str().unwrap().to_string();
    let pid = b.pids()[0];
    let ask = b.ask_group(pid, "mcp");
    until("the card", || b.view(&id)["toolRequest"].is_object());
    b.decide(&id, &b.view(&id)["toolRequest"], true).unwrap();
    let answer = ask.await.unwrap();
    b.as_peer(Some(pid), json!({"op": "background_tools_received", "restartId": answer["restartId"]})).await;
    until("the same crew member resumed", || b.pids().len() == 2 && b.view(&id)["state"] == "working");
    let v = crew_view();
    assert_eq!((v["turns"].as_u64(), v["items"][0]["tries"].as_u64()), (Some(1), Some(1)), "{v}");
    assert_eq!(v["items"][0]["agent"], id);
    b.agents.set_store_wait(Duration::from_millis(150));
    assert_eq!(b.ask_group(b.pids()[1], "ssh").await.unwrap()["code"], "not_answered");
    until("the crew needs the operator", || crew_view()["state"] == "needsYou");
    let v = crew_view();
    assert_eq!((v["turns"].as_u64(), v["items"][0]["tries"].as_u64()), (Some(0), Some(0)), "{v}");
    assert_eq!(v["items"][0]["state"], "blocked");
    assert_eq!(v["items"][0]["reason"], waits::NOT_ANSWERED);
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_a_call_that_is_kept_open_does_not_hold_the_restart_for_ever() {
    let b = reach6_bench();
    std::fs::write(b.dir.path().join("finish-interrupt"), "").unwrap();
    let (id, pid) = b.start_agent(StartReq::default());
    until("a conversation to resume", || b.view(&id)["hasHistory"] == true);
    let ask = b.ask_group(pid, "mcp");
    until("the card", || b.view(&id)["toolRequest"].is_object());
    let _open = b.agents.track_tool_call(&b.agents.guest(pid).unwrap()).unwrap().unwrap();
    b.decide(&id, &b.view(&id)["toolRequest"], true).unwrap();
    let answer = ask.await.unwrap();
    b.as_peer(Some(pid), json!({"op": "background_tools_received", "restartId": answer["restartId"]})).await;
    until("a resumed engine", || b.pids().len() == 2 && b.view(&id)["state"] == "working");
    b.agents.stop(Who::Operator, &id, true).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_a_disconnected_caller_cannot_receive_a_late_answer() {
    let b = reach6_bench();
    let (id, pid) = b.start_agent(StartReq::default());
    let host = b.host.clone();
    let (gone, hung_up) = tokio::sync::oneshot::channel();
    let req = json!({"op": REQUEST, "arguments": {"group": "mcp", "reason": "Read a ticket."}}).to_string();
    let ask = tokio::spawn(async move {
        waits::with_caller(handle_request_from(&*host, &req, Some(pid)), async { let _ = hung_up.await; }).await
    });
    until("the card", || b.view(&id)["toolRequest"].is_object());
    let card = b.view(&id)["toolRequest"].clone();
    gone.send(()).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&ask.await.unwrap()).unwrap()["code"], "cancelled");
    assert!(b.view(&id).get("toolRequest").is_none());
    assert!(b.decide(&id, &card, true).is_err());
    assert_eq!(b.pids(), [pid]);
    b.agents.stop(Who::Operator, &id, true).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn reach6_crew_defaults_attach_without_a_card_unless_explicitly_empty() {
    for empty in [false, true] {
        let b = reach6_bench();
        let seat = manager::Seat { tool_defaults: Some(vec!["mcp".into()]), no_tools: empty, ..Default::default() };
        let tools = Some(if empty { vec![] } else { vec!["skills".into()] });
        let (id, pid) = b.start_agent(StartReq { seat: Some(seat), tools, ..Default::default() });
        let ask = b.ask_group(pid, "mcp");
        if empty {
            until("explicitly empty requires a card", || b.view(&id)["toolRequest"].is_object());
            b.decide(&id, &b.view(&id)["toolRequest"], false).unwrap();
            assert_eq!(ask.await.unwrap()["code"], "refused");
        } else {
            let result = tokio::time::timeout(Duration::from_secs(2), ask).await.unwrap().unwrap();
            assert_eq!(result["ok"], true);
            assert_eq!(b.view(&id)["state"], "restarting");
            assert!(b.view(&id).get("toolRequest").is_none());
            assert!(b.view(&id)["byDefault"].as_array().unwrap().contains(&json!("search_tools")));
        }
        b.agents.stop(Who::Operator, &id, true).unwrap();
    }
}
