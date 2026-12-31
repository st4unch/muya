//! The provider test and the model list (docs/prd-agent-model-providers.md §7.4; AC-26, AC-27, AC-28, AC-58): a real
//! `muyad`, the stand-in Pi and the fake provider, under a throwaway `HOME`, loopback only.
//! `cargo test -p muyad --features test-hooks --test model_providers_test`.
#![cfg(feature = "test-hooks")]

#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use daemon::{merge, Daemon, Options};
use muya_proto::{Control, Decoder, Frame, Role};
use rig::{certs, wait_until, Provider, KEY, MODEL, SOON};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// A daemon whose temporary folder is the test's own, and everything it tells the app.
struct Rig {
    d: Daemon,
    tmp: tempfile::TempDir,
    events: Arc<Mutex<Vec<(String, Value)>>>,
}

fn rig_with(limits: &str, real_pi: Option<String>) -> Rig {
    let tmp = rig::short_dir();
    let env = vec![("TMPDIR", tmp.path().to_string_lossy().into_owned()), ("MUYA_TEST_MODEL_LIMITS", limits.to_string())];
    let d = Daemon::start(Options { env, real_pi, ..Default::default() });
    let events = listen(&d);
    Rig { d, tmp, events }
}

fn plain() -> Rig {
    rig_with("", None)
}

/// One app connection that stays and collects the events.
fn listen(d: &Daemon) -> Arc<Mutex<Vec<(String, Value)>>> {
    // The socket file can be there a moment before the daemon listens on it.
    let mut s = None;
    wait_until("the event socket", SOON, || {
        s = UnixStream::connect(d.path("m.sock")).ok();
        s.is_some()
    });
    let mut s = s.unwrap();
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "model-events")).encode()).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let (sink, welcomed) = (got.clone(), Arc::new(Mutex::new(false)));
    let seen = welcomed.clone();
    std::thread::spawn(move || {
        let mut dec = Decoder::default();
        let mut buf = [0u8; 65536];
        while let Ok(n @ 1..) = s.read(&mut buf) {
            dec.push(&buf[..n]);
            while let Ok(Some(frame)) = dec.next_frame() {
                match frame {
                    Frame::Control(Control::Welcome { .. }) => *seen.lock().unwrap() = true,
                    Frame::Control(Control::Event { name, payload }) => sink.lock().unwrap().push((name, serde_json::from_str(&payload).unwrap_or(Value::Null))),
                    _ => {}
                }
            }
        }
    });
    wait_until("the event connection", SOON, || *welcomed.lock().unwrap());
    got
}

impl Rig {
    fn of(&self, test: &str) -> Vec<Value> {
        self.events.lock().unwrap().iter().filter(|(n, e)| n == "background-config-test" && e["testId"] == test).map(|(_, e)| e.clone()).collect()
    }

    fn finished(&self, test: &str) -> Vec<Value> {
        wait_until("the end of the test", SOON, || self.of(test).iter().any(|e| e["done"] == true));
        self.of(test)
    }

    /// Runs a test to its end.
    fn test(&self, request: Value) -> Vec<Value> {
        let id = self.d.config("test", request).unwrap()["testId"].as_str().unwrap().to_string();
        self.finished(&id)
    }

    /// Folders of check 4 that are left.
    fn folders(&self) -> usize {
        std::fs::read_dir(self.tmp.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("muya-test-")).count()
    }
}

/// The final line of one check: outcome and text.
fn result(events: &[Value], check: u64) -> Option<(&str, &str)> {
    let end = events.iter().rev().find(|e| e["check"] == check && e["outcome"] != "running")?;
    Some((end["outcome"].as_str().unwrap(), end["text"].as_str().unwrap()))
}

fn chunk(delta: Value, finish: Value, usage: Value) -> String {
    json!({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": MODEL, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}], "usage": usage}).to_string()
}

fn step(events: Vec<String>) -> Value {
    json!({"path": "/v1/chat/completions", "events": events})
}

fn said(text: &str) -> Value {
    step(vec![chunk(json!({"role": "assistant", "content": text}), Value::Null, Value::Null), chunk(json!({}), json!("stop"), Value::Null), "[DONE]".into()])
}

fn called(name: &str, arguments: Value, cached: Option<u64>) -> Value {
    let call = |f: Value| chunk(json!({"tool_calls": [f]}), Value::Null, Value::Null);
    let mut usage = json!({"prompt_tokens": 2000, "completion_tokens": 1, "total_tokens": 2001});
    if let Some(n) = cached {
        usage["prompt_tokens_details"] = json!({ "cached_tokens": n });
    }
    step(vec![
        call(json!({"index": 0, "id": "c1", "type": "function", "function": {"name": name, "arguments": ""}})),
        call(json!({"index": 0, "function": {"arguments": arguments.to_string()}})),
        chunk(json!({}), json!("tool_calls"), usage),
        "[DONE]".into(),
    ])
}

fn models() -> Value {
    json!({"path": "/v1/models", "body": json!({"data": [{"id": MODEL, "context_window": 128000}]}).to_string()})
}

/// Everything a passing test asks, in order. `cached`: what check 3 reports.
fn passing(cached: Option<u64>) -> Value {
    json!([
        models(),
        said("ok"),
        called("report_ok", json!({"word": "ok"}), None),
        called("report_ok", json!({"word": "ok"}), cached),
        called("bash", json!({"command": "printf ok > muya-test.txt"}), None),
        said("done")
    ])
}

fn url(provider: &Provider) -> String {
    format!("http://127.0.0.1:{}/v1", provider.port)
}

fn example(name: &str) -> Value {
    serde_json::from_slice(&bytes(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-rpc").join(name))).unwrap()
}

/// The events of one test as the example files have them.
fn numbered(events: &[Value]) -> Value {
    let mut all = events.to_vec();
    all.iter_mut().for_each(|e| e["testId"] = json!("t-1"));
    json!(all)
}

/// A draft without a key.
fn draft(url: &str, more: Value) -> Value {
    let mut record = json!({"name": "Example proxy", "api": "openai-completions", "baseUrl": url, "auth": "none", "models": [{"id": MODEL}]});
    merge(&mut record, more);
    json!({ "provider": record })
}

fn saved(r: &Rig, fake: &Provider) -> String {
    r.d.set_up_vault();
    r.d.provider("Example proxy", &url(fake), json!({}), json!({"key": KEY}))
}

fn bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

fn listing(path: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| format!("{} {:?}", e.file_name().to_string_lossy(), bytes(&e.path()))).collect();
    all.sort();
    all
}

#[test]
fn ac58_all_four_checks_pass_for_a_draft_and_nothing_is_left() {
    let r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(passing(Some(1024))));
    let id = saved(&r, &fake);
    // A run before, so that Pi's files exist to be compared.
    let pi = r.d.pi_folder();
    std::fs::create_dir_all(pi.join("agent")).unwrap();
    std::fs::create_dir_all(pi.join("sessions")).unwrap();
    std::fs::write(pi.join("agent/models.json"), r#"{"providers":{"fake":{}}}"#).unwrap();
    std::fs::write(pi.join("sessions/one.jsonl"), "kept").unwrap();
    let files = || (bytes(&r.d.state().join("agent-config.json")), bytes(&r.d.home().join(".claude/muya-ssh-vault.enc")), listing(&pi.join("agent")), listing(&pi.join("sessions")));
    let before = files();

    // The edited form of the saved provider: the same destination, so the stored key is used.
    let events = r.test(json!({"id": id, "provider": {"name": "Being renamed"}}));
    for check in 1..=4 {
        assert_eq!(result(&events, check).map(|x| x.0), Some("passed"), "check {check}: {events:?}");
    }
    assert_eq!(result(&events, 3).unwrap().1, "1024 cached tokens");
    assert_eq!(numbered(&events), example("test-events-passed.json"));
    assert_eq!(events.iter().find(|e| e["check"] == 3 && e["outcome"] == "passed").unwrap()["cachedTokens"], 1024);
    assert_eq!(files(), before);
    assert_eq!(r.folders(), 0);
    assert_eq!(r.d.status()["grants"], 0);
    let asked = fake.of("request");
    assert_eq!(asked.len(), 6, "{asked:?}");
    assert!(asked.iter().all(|a| a["headers"]["authorization"] == format!("Bearer {KEY}")));
    assert!(!format!("{events:?}").contains(KEY));
    let check3: Vec<&Value> = asked.iter().filter(|a| a["body"].as_str().unwrap().contains("tool_choice")).collect();
    assert_eq!(check3.len(), 2);
    assert_eq!(check3[0]["body"], check3[1]["body"], "the same prefix twice");
}

#[test]
fn a_test_of_a_saved_provider_keeps_the_outcome_and_the_rev() {
    let r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(passing(None)));
    let id = saved(&r, &fake);
    let before = r.d.view_of(&id);
    let answer = r.d.config("test", json!({ "id": id })).unwrap();
    assert_eq!(answer, example("test.answer.json"));
    let events = r.finished("t-1");
    assert_eq!(result(&events, 3), Some(("passed", "no caching reported")));
    assert_eq!(result(&events, 4), Some(("passed", "")), "{events:?}");
    let after = r.d.view_of(&id);
    assert_eq!(after["rev"], before["rev"]);
    let kept = after["lastTest"]["checks"].as_array().unwrap();
    assert_eq!(kept.len(), 4);
    assert_eq!(kept[2], json!({"check": 3, "outcome": "passed", "text": "no caching reported"}));
    // The models of the server, for "Load models".
    let listed = Provider::start(r.d.dir.path(), "list", Some(json!([models()])));
    let got = r.d.config("models", draft(&url(&listed), json!({"models": []}))).unwrap();
    assert_eq!(got, example("models.json"));
}

#[test]
fn ac58_a_draft_with_another_host_and_no_key_is_refused_and_the_host_gets_nothing() {
    let r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([])));
    let other = Provider::start(r.d.dir.path(), "other", Some(json!([models()])));
    let id = saved(&r, &fake);
    let request = json!({"id": id, "provider": {"baseUrl": url(&other)}});
    for method in ["test", "models"] {
        let e = r.d.config(method, request.clone()).unwrap_err();
        assert!(e.starts_with("KEY_REQUIRED: "), "{method}: {e}");
    }
    // Also another path, another format or another sign-in of the same host.
    for change in [json!({"baseUrl": format!("{}/other", url(&fake))}), json!({"api": "openai-responses"}), json!({"auth": "x-api-key"})] {
        let e = r.d.config("test", json!({"id": id, "provider": change})).unwrap_err();
        assert!(e.starts_with("KEY_REQUIRED: "), "{change}: {e}");
    }
    // The check before a save uses the key where that save takes it: another path of the same server, no other server.
    let shown = r.d.view_of(&id)["rev"].clone();
    let check = |change: Value| r.d.config("check", json!({"id": id, "shown": shown, "provider": change}));
    assert!(check(json!({"baseUrl": url(&other)})).unwrap_err().starts_with("KEY_REQUIRED: "));
    assert!(other.log().is_empty() && fake.log().is_empty());
    assert_eq!(check(json!({"baseUrl": format!("{}/other", url(&fake))})).unwrap()["passed"], false);
    assert!(fake.of("request").iter().all(|r| r["path"].as_str().unwrap().contains("/other/")), "{:?}", fake.log());
    let asked = fake.log().len();
    assert!(asked > 0 && other.log().is_empty());
    assert_eq!(r.d.status()["grants"], 0);
    // With the key typed, the new host is the operator's choice.
    let mut typed = request;
    typed["key"] = json!("typed-dummy-key");
    assert!(r.d.config("models", typed).is_ok());
    assert_eq!(other.of("request")[0]["headers"]["authorization"], "Bearer typed-dummy-key");
    assert_eq!(fake.log().len(), asked);
}

const REFUSED: &str = "The server refused the sign-in. The key is wrong, or the address is not the path for models.";

#[test]
fn ac26_every_failure_carries_its_text() {
    let r = plain();
    let dir = r.d.dir.path().to_path_buf();
    let answer = |status: u64, kind: &str, body: &str| json!({"path": "/v1/chat/completions", "status": status, "headers": {"content-type": kind, "location": "http://127.0.0.1:9/"}, "body": body});
    let cases: Vec<(&str, Value, u64, &str)> = vec![
        ("401", answer(401, "application/json", "{}"), 2, REFUSED),
        ("403", answer(403, "application/json", "{}"), 2, REFUSED),
        // A gateway that serves its models under a longer path.
        ("longer path", answer(401, "application/json", r#"{"error":{"type":"authentication_error"}}"#), 2,
            "The server refused the sign-in. The key is wrong, or the address is not the path for models. Some gateways serve models under a longer path than /v1; look it up in the gateway's documentation."),
        ("404", answer(404, "application/json", "{}"), 2, "No such path or model. Check `/v1` and the type."),
        ("302", answer(302, "text/plain", ""), 2, "The server redirects to another address. Enter the final address."),
        ("html", answer(200, "text/html; charset=utf-8", "<html>"), 2, "This address answers with a web page, not with a model. Check the address."),
        ("429", answer(429, "application/json", "{}"), 2, "The server says there were too many requests. Try again later."),
        ("429 with a reason", answer(429, "application/json", r#"{"error":{"message":"Rate limit reached: 3 per minute."}}"#), 2,
            "The server says there were too many requests. Try again later. It said: Rate limit reached: 3 per minute."),
        ("429 without credit", answer(429, "application/json", r#"{"error":{"message":"You exceeded your current quota.","code":"insufficient_quota"}}"#), 2,
            "The account of this key has no credit left, or its limit is used up. Waiting may not help: check the plan and billing at the provider. It said: You exceeded your current quota."),
        ("500", answer(500, "application/json", "broken\nthing"), 2, "The server answered with error 500. broken thing"),
        ("one piece", answer(200, "application/json", r#"{"choices":[]}"#), 2, "The server does not stream."),
        ("another format", step(vec![r#"{"type":"message_start"}"#.into()]), 2, "The answer is not in the chosen format. Check the type."),
        ("no tool call", said("I would rather not."), 3, "This model did not call a tool, so it cannot run agents."),
    ];
    for (what, chat, check, text) in cases {
        let mut steps = vec![json!({"path": "/v1/models", "status": 404, "body": ""})];
        if check == 3 {
            steps.push(said("ok"));
        }
        steps.push(chat);
        let fake = Provider::start(&dir, what, Some(json!(steps)));
        let events = r.test(draft(&url(&fake), json!({})));
        assert_eq!(result(&events, 1), Some(("skipped", "This server gives no model list. Type the model names.")), "{what}");
        assert_eq!(result(&events, check), Some(("failed", text)), "{what}: {events:?}");
        assert_eq!(result(&events, check + 1), None, "{what}: it stops at the first failed check");
    }
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let events = r.test(draft(&format!("http://127.0.0.1:{closed}/v1"), json!({})));
    assert_eq!(result(&events, 2), Some(("failed", "Can't reach 127.0.0.1. Check the address and VPN.")), "{events:?}");
    let own = certs(&dir, &["127.0.0.1"]);
    let tls = Provider::tls(&dir, "tls", Some(json!([])), &own);
    let events = r.test(draft(&format!("https://127.0.0.1:{}/v1", tls.port), json!({})));
    assert_eq!(result(&events, 2), Some(("failed", "The certificate is not trusted on this Mac.")), "{events:?}");
    assert_eq!(r.d.status()["grants"], 0);
    assert_eq!(r.folders(), 0);
}

#[test]
fn ac27_a_400_that_names_a_setting_offers_it_and_the_next_test_passes() {
    let r = plain();
    let refused = json!({"path": "/v1/chat/completions", "status": 400, "body": r#"{"error":{"message":"Unsupported parameter: 'max_tokens'."}}"#});
    let mut steps = vec![models(), refused];
    steps.extend(passing(None).as_array().unwrap().iter().cloned());
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!(steps)));
    let id = saved(&r, &fake);
    let events = r.test(json!({ "id": id }));
    assert_eq!(numbered(&events), example("test-events-failed.json"));
    let failed = events.iter().find(|e| e["outcome"] == "failed").unwrap();
    assert_eq!((failed["check"].clone(), failed["suggestedCompat"].clone()), (json!(2), json!({"field": "maxTokensField", "value": "max_completion_tokens"})));
    // The one click: save the setting and test again.
    r.d.edit(&id, json!({"provider": {"compat": {"maxTokensField": "max_completion_tokens"}}})).unwrap();
    let events = r.test(json!({ "id": id }));
    assert_eq!(result(&events, 2), Some(("passed", "")), "{events:?}");
    assert_eq!(result(&events, 4), Some(("passed", "")), "{events:?}");
    let last: Value = serde_json::from_str(fake.of("request")[3]["body"].as_str().unwrap()).unwrap();
    assert!(last["max_completion_tokens"].is_u64() && last["max_tokens"].is_null(), "{last}");
    assert_eq!(r.d.view_of(&id)["compat"], json!({"maxTokensField": "max_completion_tokens"}));
}

#[test]
fn claude_without_caching_is_offered_cache_control_and_the_error_text_hides_the_key() {
    let r = plain();
    let echo = json!({"path": "/v1/chat/completions", "status": 400, "body": format!("bad key {KEY} given")});
    let mut steps = passing(Some(0)).as_array().unwrap().clone();
    steps.push(models());
    steps.push(echo);
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!(steps)));
    r.d.set_up_vault();
    let mut request = draft(&url(&fake), json!({"auth": "bearer", "models": [{"id": "claude-x"}]}));
    request["key"] = json!(KEY);
    let events = r.test(request.clone());
    assert_eq!(events.iter().find(|e| e["check"] == 3 && e["outcome"] == "passed").unwrap()["suggestedCompat"], json!({"field": "cacheControlFormat", "value": "anthropic"}), "{events:?}");
    let events = r.test(request);
    assert_eq!(result(&events, 2), Some(("failed", "The server answered with error 400. bad key [removed] given")), "{events:?}");
}

#[test]
fn only_one_test_runs_at_a_time_and_it_can_be_cancelled() {
    let r = plain();
    let hang = json!({"path": "/v1/chat/completions", "events": [], "then": "hang"});
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([models(), hang])));
    let first = r.d.config("test", draft(&url(&fake), json!({}))).unwrap()["testId"].as_str().unwrap().to_string();
    wait_until("check 2", SOON, || fake.of("request").len() == 2);
    let e = r.d.config("test", draft(&url(&fake), json!({}))).unwrap_err();
    assert!(e.starts_with("LIMIT: "), "{e}");
    assert_eq!(fake.of("request").len(), 2);
    assert_eq!(r.d.config("testCancel", json!({ "testId": first })).unwrap(), json!({}));
    let events = r.finished(&first);
    assert_eq!(result(&events, 2), Some(("skipped", "")));
    wait_until("the grant to go", SOON, || r.d.status()["grants"] == 0);
    assert!(r.d.config("test", draft(&url(&fake), json!({}))).is_ok(), "the next one may start");
}

#[test]
fn a_check_has_a_limit_and_a_lock_stops_a_test_that_uses_a_key() {
    let hang = json!({"path": "/v1/chat/completions", "events": [], "then": "hang"});
    let r = rig_with("check_ms=1000", None);
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([models(), hang.clone()])));
    let events = r.test(draft(&url(&fake), json!({})));
    assert_eq!(result(&events, 2), Some(("failed", "No answer within 60 seconds.")), "{events:?}");

    let r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([models(), hang.clone(), models(), hang])));
    let id = saved(&r, &fake);
    // The operator's Lock, then the removal of the provider whose key a draft borrowed.
    for (request, lock) in [(json!({ "id": id }), true), (json!({"id": id, "provider": {"name": "Draft"}}), false)] {
        let asked = fake.of("request").len();
        let test = r.d.config("test", request).unwrap()["testId"].as_str().unwrap().to_string();
        wait_until("check 2", SOON, || fake.of("request").len() == asked + 2);
        if lock {
            r.d.rpc("vault.lock", json!({})).unwrap();
        } else {
            r.d.config("remove", json!({ "id": id })).unwrap();
        }
        let events = r.finished(&test);
        let text = if lock { "The Password Store was locked, so the test stopped." } else { "The provider changed, so the test stopped." };
        assert_eq!(result(&events, 2), Some(("failed", text)), "{events:?}");
        assert_eq!(r.d.status()["grants"], 0);
        if lock {
            r.d.unlock();
        }
    }
}

#[test]
fn ac28_nothing_is_asked_before_a_test_or_the_model_list() {
    let r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([models()])));
    let id = saved(&r, &fake);
    r.d.config("get", json!({})).unwrap();
    r.d.config("place", json!({ "id": id })).unwrap();
    r.d.edit(&id, json!({"provider": {"name": "New name"}})).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(fake.log().is_empty(), "{:?}", fake.log());
    r.d.config("models", json!({ "id": id })).unwrap();
    assert_eq!(fake.of("request").len(), 1);
}

#[test]
fn the_line_per_proxied_request_is_off_until_switched_on_and_stays_on_after_a_restart() {
    let mut r = plain();
    let mut steps = Vec::new();
    for _ in 0..3 {
        steps.extend(passing(None).as_array().unwrap().iter().cloned());
    }
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!(steps)));
    let log = r.d.home().join(".claude/muya-debug.log");
    let lines = || String::from_utf8_lossy(&bytes(&log)).lines().filter(|l| l.contains("[model] ")).map(str::to_string).collect::<Vec<_>>();
    r.test(draft(&url(&fake), json!({})));
    assert!(lines().is_empty());
    r.d.rpc("debug_log.set", json!({"enabled": true, "path": ""})).unwrap();
    r.test(draft(&url(&fake), json!({})));
    let before = lines().len();
    assert!(before > 0);
    r.d.restart();
    r.events = listen(&r.d);
    r.test(draft(&url(&fake), json!({})));
    let all = lines();
    assert!(all.len() > before, "{all:?}");
    // Run, provider, status class, code, bytes and time: never an address or a model.
    assert!(all.iter().all(|l| l.contains("run=provider-test provider=muya-test-") && l.contains(" status=2xx ") && !l.contains("127.0.0.1") && !l.contains(MODEL)), "{all:?}");
}

#[test]
fn needs_key_tells_a_lost_vault_entry_from_a_key_never_entered() {
    let mut r = plain();
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([])));
    r.d.set_up_vault();
    let never = r.d.provider("Never", &url(&fake), json!({"auth": "bearer"}), json!({}));
    let stored = r.d.provider("Example proxy", &url(&fake), json!({}), json!({"key": KEY}));
    let shown = |r: &Rig, id: &str| {
        let p = r.d.view_of(id);
        assert!(p.get("keyStored").is_none(), "{p}");
        (p["state"].clone(), p.get("keyLost").cloned(), p["rev"].clone())
    };
    let ready = shown(&r, &stored);
    assert_eq!((ready.0.as_str(), ready.1), (Some("ready"), None));
    assert_eq!((shown(&r, &never).0, shown(&r, &never).1), (json!("needs_key"), None));
    // A record from before this was noted takes it up at the next unlock, with the same `rev`.
    let file = r.d.state().join("agent-config.json");
    let mut all: Value = serde_json::from_slice(&bytes(&file)).unwrap();
    all["providers"].as_array_mut().unwrap().iter_mut().for_each(|p| {
        p.as_object_mut().unwrap().remove("keyStored");
    });
    std::fs::write(&file, all.to_string()).unwrap();
    r.d.restart();
    r.d.unlock();
    assert_eq!(shown(&r, &stored).2, ready.2);
    // The vault and with it the entry is gone.
    std::fs::remove_file(r.d.home().join(".claude/muya-ssh-vault.enc")).unwrap();
    r.d.restart();
    r.d.set_up_vault();
    assert_eq!((shown(&r, &stored).0, shown(&r, &stored).1), (json!("needs_key"), Some(json!(true))));
    assert_eq!(shown(&r, &never).1, None);
    r.d.config("remove", json!({ "id": never })).unwrap();
    let mut got = r.d.config("get", json!({})).unwrap();
    let p = &mut got["providers"][0];
    for (field, to) in [("id", json!("muya-example-7f3a91c04b2d")), ("rev", json!("b1946ac92492d234")), ("createdAt", json!(1_798_070_400_000u64)), ("changedAt", json!(1_798_070_400_000u64)), ("baseUrl", json!("http://127.0.0.1:4000/v1"))] {
        assert!(!p[field].is_null(), "{field} missing");
        p[field] = to;
    }
    assert_eq!(got, example("get-key-lost.json"));
}

#[test]
fn without_pi_the_fourth_check_is_skipped() {
    let r = plain();
    std::fs::remove_dir_all(r.d.pi_folder().join("app-1.11.0")).unwrap();
    let fake = Provider::start(r.d.dir.path(), "model", Some(passing(Some(1024))));
    let events = r.test(draft(&url(&fake), json!({})));
    assert_eq!(numbered(&events), example("test-events-no-pi.json"));
    assert_eq!(fake.of("request").len(), 4);
}

#[test]
fn a_login_variable_holding_a_key_is_removed_whatever_its_name_and_muyas_own_stay() {
    let names = ["MUYA_COPY", "PI_COPY", "MUYA_BACKGROUND", "PI_CODING_AGENT_DIR"];
    let zshenv = names.map(|n| format!("export {n}={KEY}\n")).concat();
    let d = Daemon::start(Options { zshenv, ..Default::default() });
    let fake = Provider::start(d.dir.path(), "model", None);
    d.set_up_vault();
    let id = d.provider("Example proxy", &url(&fake), json!({}), json!({"key": KEY}));
    let (agent, first) = d.run_agent("env", "ENV MUYA_COPY", json!({"engine": "pi", "model": format!("{id}/{MODEL}")}));
    let mut got = vec![first];
    got.extend(names[1..].iter().map(|n| d.ask(&agent, &format!("ENV {n}")).unwrap()));
    // The last two are set by Muya itself, after the removal.
    assert_eq!(got, ["not set", "not set", "set", "set"]);
}

/// Check 4 where the model runs `command` instead of writing the file.
fn shell_step(command: &str) -> Value {
    let mut steps = passing(None).as_array().unwrap().clone();
    steps[4] = called("bash", json!({ "command": command }), None);
    json!(steps)
}

#[test]
fn check_4_takes_nothing_but_a_short_regular_file_as_proof() {
    let r = plain();
    for command in ["mkfifo muya-test.txt", "ln -s /dev/zero muya-test.txt"] {
        let fake = Provider::start(r.d.dir.path(), command.split(' ').next().unwrap(), Some(shell_step(command)));
        let events = r.test(draft(&url(&fake), json!({})));
        assert_eq!(result(&events, 4), Some(("failed", "The model did not write the file with a shell command.")), "{command}: {events:?}");
        assert_eq!((r.folders(), r.d.status()["grants"].clone()), (0, json!(0)), "{command}");
    }
    let fake = Provider::start(r.d.dir.path(), "after", Some(passing(None)));
    assert_eq!(result(&r.test(draft(&url(&fake), json!({}))), 4), Some(("passed", "")));
}

#[test]
fn the_pi_of_a_draft_gets_neither_its_named_variables_nor_a_copy_of_its_key() {
    let zshenv = format!("export COPY_OF_KEY={KEY}\nexport NAMED_BY_DRAFT=something-else\nexport NOT_NAMED=stays-here\n");
    let d = Daemon::start(Options { zshenv, ..Default::default() });
    let tmp = rig::short_dir();
    let events = listen(&d);
    let r = Rig { d, tmp, events };
    let fake = Provider::start(r.d.dir.path(), "model", Some(passing(None)));
    let mut request = draft(&url(&fake), json!({"auth": "bearer", "envNames": ["NAMED_BY_DRAFT"]}));
    request["key"] = json!(KEY);
    let events = r.test(request);
    assert_eq!(result(&events, 4), Some(("passed", "")), "{events:?}");
    let env = r.d.starts().pop().unwrap()["env"].clone();
    let has = |name: &str| env.as_array().unwrap().iter().any(|n| n == name);
    assert!(has("NOT_NAMED") && has("MUYA_BACKGROUND"), "{env}");
    assert!(!has("COPY_OF_KEY") && !has("NAMED_BY_DRAFT"), "{env}");
}

#[test]
fn folders_left_by_a_killed_daemon_go_at_start_and_others_stay() {
    let mut r = plain();
    let tmp = r.tmp.path().to_path_buf();
    let folder = |name: &str, lock: bool| {
        let at = tmp.join(name);
        std::fs::create_dir_all(at.join("work")).unwrap();
        lock.then(|| std::fs::File::create(at.join("in-use")).unwrap());
        at
    };
    let (left, held, unmarked, other) = (folder("muya-test-left", true), folder("muya-test-held", true), folder("muya-test-unmarked", false), folder("kept", true));
    // Another daemon's test that is running.
    let holder = std::fs::File::open(held.join("in-use")).unwrap();
    // SAFETY: plain flock(2) on an open file.
    assert_eq!(unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&holder), libc::LOCK_EX) }, 0);
    r.d.restart();
    assert!(!left.exists(), "left over");
    assert!(held.exists() && unmarked.exists() && other.exists());
}

#[test]
fn an_error_text_of_the_server_holds_no_hidden_characters() {
    let r = plain();
    let said = json!({"path": "/v1/chat/completions", "status": 500, "body": "safe\u{202e}txt\u{200b}.\u{2066}exe\u{feff}"});
    let fake = Provider::start(r.d.dir.path(), "model", Some(json!([models(), said])));
    let events = r.test(draft(&url(&fake), json!({})));
    assert_eq!(result(&events, 2), Some(("failed", "The server answered with error 500. safetxt.exe")), "{events:?}");
}

#[test]
#[ignore = "needs MUYA_TEST_PI, an installed Pi 1.11.0"]
fn ac58_check_4_with_the_real_pi_writes_the_file_from_its_sandbox() {
    let app = std::env::var("MUYA_TEST_PI").expect("MUYA_TEST_PI");
    let r = rig_with("", Some(app));
    let fake = Provider::start(r.d.dir.path(), "model", Some(passing(None)));
    let events = r.test(draft(&url(&fake), json!({})));
    assert_eq!(result(&events, 4), Some(("passed", "")), "{events:?}");
    assert_eq!(r.folders(), 0);
    assert!(!r.d.pi_folder().join("sessions").exists() || listing(&r.d.pi_folder().join("sessions")).is_empty());
}

/// All four checks against a server that runs, for example a model on this Mac.
#[test]
#[ignore = "needs MUYA_TEST_PI, MUYA_TEST_MODEL_URL and MUYA_TEST_MODEL_ID"]
fn live_a_running_server_passes_every_check() {
    let var = |n: &str| std::env::var(n).expect(n);
    let r = rig_with("", Some(var("MUYA_TEST_PI")));
    let events = r.test(draft(&var("MUYA_TEST_MODEL_URL"), json!({"models": [{"id": var("MUYA_TEST_MODEL_ID"), "contextWindow": 32768, "maxTokens": 8192}]})));
    for check in 1..=4 {
        assert_eq!(result(&events, check).map(|r| r.0), Some("passed"), "check {check}: {events:?}");
    }
}
