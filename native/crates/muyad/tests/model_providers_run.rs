//! Agents with a custom model on the finished path (docs/prd-agent-model-providers.md §11): the real `muyad` and its
//! manager, the stand-in Pi and the fake provider. `cargo build --workspace` first, then
//! `cargo test -p muyad --features test-hooks --test model_providers_run`.
#![cfg(feature = "test-hooks")]

#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use daemon::{Daemon, Options};
use rig::{wait_until, Provider, KEY, MODEL, SOON};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const OTHER_MODEL: &str = "Pi chose another model than the one asked for.";
const ONLY_PI: &str = "This model works only with Pi.";

fn daemon() -> Daemon {
    Daemon::start(Options::default())
}

fn with_env(env: &[(&'static str, &str)]) -> Daemon {
    Daemon::start(Options { env: env.iter().map(|(k, v)| (*k, v.to_string())).collect(), ..Default::default() })
}

fn url(p: &Provider) -> String {
    format!("http://127.0.0.1:{}/v1", p.port)
}

fn fake(d: &Daemon, name: &str) -> Provider {
    Provider::start(d.dir.path(), name, None)
}

/// A provider with the key and one header, and `<id>/<model>`.
fn keyed(d: &Daemon, name: &str, to: &Provider, more: Value) -> (String, String) {
    let mut extra = json!({"key": KEY, "headers": {"x-team": "TEAM-VALUE-0815"}});
    daemon::merge(&mut extra, more);
    let id = d.provider(name, &url(to), json!({"headerNames": ["x-team"]}), extra);
    let model = format!("{id}/{MODEL}");
    (id, model)
}

fn keyless(d: &Daemon, name: &str, to: &Provider) -> (String, String) {
    let id = d.provider(name, &url(to), json!({"auth": "none"}), json!({}));
    let model = format!("{id}/{MODEL}");
    (id, model)
}

fn files_of(dir: &Path, all: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => files_of(&e.path(), all),
            Ok(t) if t.is_file() => all.push(e.path()),
            _ => {}
        }
    }
}

fn contains(file: &Path, what: &str) -> bool {
    std::fs::read(file).unwrap_or_default().windows(what.len()).any(|w| w == what.as_bytes())
}

#[test]
fn ac1_ac2_ac57_the_key_reaches_the_provider_and_nothing_else_shows_it() {
    let d = daemon();
    let provider = fake(&d, "model");
    d.set_up_vault();
    let entry = d.rpc("vault.add", json!({"label": "proxy key", "secretKind": "token", "secret": KEY})).unwrap()["id"].as_str().unwrap().to_string();
    let id = d.provider("Example proxy", &url(&provider), json!({}), json!({"keyFrom": entry}));
    let file = d.state().join("agent-config.json");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!contains(&file, KEY));

    // Its environment and arguments as Pi and its shell see them.
    let task = format!("TOOL bash {}", json!({"command": "env > env.txt; ps -E -ww -o command= -p $PPID > pi.txt; echo seen"}));
    let (agent, reply) = d.run_agent("one", &task, json!({"engine": "pi", "model": format!("{id}/{MODEL}")}));
    assert_eq!(reply, "tool said: seen\n");
    let asked = provider.of("request");
    assert!(asked.len() == 2 && asked.iter().all(|r| r["headers"]["authorization"] == format!("Bearer {KEY}")), "{asked:?}");
    d.config("get", json!({})).unwrap();
    d.close(&agent);

    let mut all = vec![];
    files_of(&d.home(), &mut all);
    files_of(&d.work(), &mut all);
    assert!(all.iter().any(|f| f.ends_with("env.txt")) && std::fs::metadata(d.work().join("pi.txt")).unwrap().len() > 0);
    assert!(all.iter().any(|f| f.ends_with("muyad.log")), "the daemon's log is among the files");
    let found: Vec<&PathBuf> = all.iter().filter(|f| contains(f, KEY)).collect();
    assert!(found.is_empty(), "{found:?}");
    assert!(!d.seen.borrow().join("\n").contains(KEY));
}

/// The credential tools of a tab agent.
#[test]
fn ac3_list_secrets_and_run_with_secrets_know_no_provider_entry() {
    let d = daemon();
    let provider = fake(&d, "model");
    d.set_up_vault();
    let (id, _) = keyed(&d, "Example proxy", &provider, json!({}));
    d.rpc("vault.add", json!({"label": "ordinary", "secretKind": "token", "secret": "dummy-value-123456"})).unwrap();
    let (listed, failed) = d.tool("list_secrets", json!({}));
    assert!(!failed && listed.contains("ordinary"), "{listed}");
    assert!(!listed.contains("muya-") && !listed.contains("Example proxy"), "{listed}");
    for name in [id.as_str(), "Example proxy"] {
        let (said, failed) = d.tool("run_with_secrets", json!({"command": "echo \"[$V]\"", "secrets": [{"name": name, "env": "V"}]}));
        assert!(failed || said.contains("ambiguous") || !said.contains(KEY), "{said}");
        assert!(!said.contains(KEY) && !said.contains("TEAM-VALUE"), "{said}");
    }
}

#[test]
fn ac4_a_destination_changed_on_disk_refuses_the_start() {
    let mut d = daemon();
    let (provider, other) = (fake(&d, "model"), fake(&d, "other"));
    d.set_up_vault();
    let (_, model) = keyed(&d, "Example proxy", &provider, json!({}));
    let file = d.state().join("agent-config.json");
    let good = std::fs::read(&file).unwrap();
    let changes = [
        ("api", json!("openai-responses")),
        ("baseUrl", json!(url(&other))),
        ("auth", json!("x-api-key")),
        ("headerNames", json!(["x-group"])),
        ("network", json!("direct")),
        ("plainHttp", json!(true)),
    ];
    for (field, to) in changes {
        let mut saved: Value = serde_json::from_slice(&good).unwrap();
        saved["providers"][0][field] = to;
        d.kill();
        std::fs::write(&file, saved.to_string()).unwrap();
        d.restart();
        d.unlock();
        let e = d.start_agent("one", "hello", json!({"model": model})).unwrap_err();
        assert_eq!(e, "Example proxy was changed outside Muya. Review it under Agents › Configuration.", "{field}");
    }
    assert!(d.starts().is_empty() && d.agents().is_empty());

    // Locked, the address changed and no key asked for: nothing of the vault goes there.
    let mut saved: Value = serde_json::from_slice(&good).unwrap();
    (saved["providers"][0]["baseUrl"], saved["providers"][0]["auth"], saved["providers"][0]["headerNames"]) = (json!(url(&other)), json!("none"), json!([]));
    d.kill();
    std::fs::write(&file, saved.to_string()).unwrap();
    d.restart();
    assert!(d.locked());
    let _ = d.run_agent("two", "hello", json!({"model": model}));
    let sent = other.of("request");
    assert!(sent.len() == 1 && !format!("{sent:?}").contains("SENTINEL") && !format!("{sent:?}").contains("TEAM-VALUE"), "{sent:?}");
    assert!(provider.of("request").is_empty());
}

#[test]
fn ac20_only_the_exact_model_and_the_model_pi_names_get_a_task() {
    let d = with_env(&[("MUYA_TEST_MODEL_LIMITS", "state_ms=800")]);
    let provider = fake(&d, "model");
    let (id, model) = keyless(&d, "Example proxy", &provider);
    let e = d.start_agent("one", "hello", json!({"model": format!("{id}/exam")})).unwrap_err();
    assert_eq!(e, "The model exam no longer exists. Choose another one.");
    assert!(d.starts().is_empty() && d.agents().is_empty());

    let replaced = [("provider", "muya-other-000000000002"), ("id", "example-model-2"), ("api", "openai-responses"), ("baseUrl", "https://muya.invalid/m/x")];
    let silent = ("state", "Pi did not say which model it uses.");
    for (field, value) in replaced.into_iter().chain([silent]) {
        let says = if field == "state" { json!({"state": "silent"}) } else { json!({"model": {field: value}}) };
        std::fs::write(d.standin("standin.json"), says.to_string()).unwrap();
        let why = if field == "state" { value } else { OTHER_MODEL };
        // The start can return before the answer, or with it.
        match d.start_agent(field, "hello", json!({"model": model})) {
            Ok(v) => assert_eq!(d.wait_state(v["id"].as_str().unwrap(), "failed")["error"], why, "{field}"),
            Err(e) => assert_eq!(e, why, "{field}"),
        }
    }
    assert!(provider.log().is_empty(), "no task reached a model: {:?}", provider.log());
    std::fs::remove_file(d.standin("standin.json")).unwrap();
    assert_eq!(d.run_agent("fine", "hello", json!({"model": model})).1, "hello tools=bash users=1");
}

/// A stream that is left open and unread by the agent.
fn hanging(d: &Daemon, name: &str, streams: usize) -> Provider {
    let step = json!({"path": "/v1/chat/completions", "events": ["one", "two"], "then": "hang"});
    let mut steps = vec![step; streams];
    steps.extend(vec![json!({"path": "/v1/chat/completions", "events": [r#"{"choices":[{"delta":{"content":"later"}}]}"#]}); 4]);
    Provider::start(d.dir.path(), name, Some(Value::Array(steps)))
}

fn closed_within_a_second(provider: &Provider, already: usize, since: u64) {
    wait_until("the provider's connection to close", SOON, || provider.of("close").len() > already);
    let close = provider.of("close")[already].clone();
    assert!(close["by"] == "peer" && close["t"].as_u64().unwrap() <= since + 1000, "{close} after {since}");
}

#[test]
fn ac21_after_an_idle_lock_a_run_goes_on_and_only_a_usable_key_starts() {
    let d = with_env(&[("MUYA_VAULT_IDLE_SECS", "10"), ("MUYA_VAULT_IDLE_APP_ONLY", "1")]);
    let (plain, kept) = (fake(&d, "plain"), fake(&d, "kept"));
    d.set_up_vault();
    let (_, off) = keyed(&d, "Plain", &plain, json!({}));
    let (_, on) = keyed(&d, "Kept", &kept, json!({"keepWhileLocked": true}));
    let (running, _) = d.run_agent("running", "hello", json!({"model": off}));
    let (closed_off, _) = d.run_agent("off", "hello", json!({"model": off}));
    let (closed_on, _) = d.run_agent("on", "hello", json!({"model": on}));
    d.close(&closed_off);
    d.close(&closed_on);
    wait_until("the idle lock", Duration::from_secs(40), || d.locked());

    let (starts, sent) = (d.starts().len(), plain.of("request").len());
    assert_eq!(d.start_agent("new", "hello", json!({"model": off})).unwrap_err(), muya_core::credstore::LOCKED_MSG);
    assert_eq!(d.ask(&closed_off, "again").unwrap_err(), muya_core::credstore::LOCKED_MSG);
    assert_eq!((d.starts().len(), plain.of("request").len()), (starts, sent));
    assert_eq!(d.ask(&running, "more").unwrap(), "more tools=bash users=1");
    assert_eq!(plain.of("request").len(), sent + 1);

    let before = kept.of("request").len();
    d.run_agent("new", "hello", json!({"model": on}));
    d.ask(&closed_on, "again").unwrap();
    assert_eq!(kept.of("request").len(), before + 2);
}

#[test]
fn ac54_the_operators_lock_cuts_a_stream_and_a_restart_needs_one_unlock() {
    let mut d = daemon();
    d.set_up_vault();
    let provider = hanging(&d, "model", 1);
    let (_, model) = keyed(&d, "Example proxy", &provider, json!({"keepWhileLocked": true}));
    assert_eq!(d.run_agent("one", "READ 4", json!({"model": model})).1, "paused");
    assert!(provider.of("close").is_empty());
    let at = rig::now_ms();
    d.rpc("vault.lock", json!({})).unwrap();
    closed_within_a_second(&provider, 0, at);
    assert_eq!(d.start_agent("two", "hello", json!({"model": model})).unwrap_err(), muya_core::credstore::LOCKED_MSG);
    d.restart();
    assert_eq!(d.start_agent("three", "hello", json!({"model": model})).unwrap_err(), muya_core::credstore::LOCKED_MSG);
    d.unlock();
    d.start_agent("four", "hello", json!({"model": model})).unwrap();
}

#[test]
fn an_agent_that_was_open_during_a_lock_works_again_after_the_unlock() {
    let d = daemon();
    d.set_up_vault();
    let provider = fake(&d, "model");
    let (_, model) = keyed(&d, "Example proxy", &provider, json!({}));
    let (id, _) = d.run_agent("one", "hello", json!({"model": model}));
    d.rpc("vault.lock", json!({})).unwrap();
    assert_eq!(d.ask(&id, "more").unwrap_err(), muya_core::credstore::LOCKED_MSG);
    d.unlock();
    let sent = provider.of("request").len();
    assert!(d.ask(&id, "more").unwrap().starts_with("more "));
    assert_eq!(provider.of("request").len(), sent + 1);
    // Also when nobody wrote to it while the store was locked.
    d.rpc("vault.lock", json!({})).unwrap();
    d.unlock();
    assert!(d.ask(&id, "again").unwrap().starts_with("again "));
    assert_eq!(provider.of("request").len(), sent + 2);
}

#[test]
fn ac64_end_access_ends_a_stream_every_grant_and_every_held_key() {
    let d = with_env(&[("MUYA_VAULT_IDLE_SECS", "10"), ("MUYA_VAULT_IDLE_APP_ONLY", "1")]);
    d.set_up_vault();
    let (streaming, other) = (hanging(&d, "model", 1), fake(&d, "other"));
    let (_, kept) = keyed(&d, "Kept", &other, json!({"keepWhileLocked": true}));
    let (_, plain) = keyed(&d, "Plain", &streaming, json!({}));
    assert_eq!(d.run_agent("one", "READ 4", json!({"model": plain})).1, "paused");
    wait_until("the idle lock", Duration::from_secs(40), || d.locked());
    assert_eq!(d.status(), json!({"grants": 1, "heldKeys": 1, "waitingKeys": 0, "handedCopies": 0}));
    let at = rig::now_ms();
    assert_eq!(d.config("endAccess", json!({})).unwrap(), json!({}));
    closed_within_a_second(&streaming, 0, at);
    assert_eq!(d.status(), json!({"grants": 0, "heldKeys": 0, "waitingKeys": 0, "handedCopies": 0}));
    for model in [&kept, &plain] {
        assert_eq!(d.start_agent("two", "hello", json!({"model": model})).unwrap_err(), muya_core::credstore::LOCKED_MSG);
    }
    d.unlock();
    d.config("endAccess", json!({})).unwrap();
    assert!(d.locked());
}

fn no_grant_within_a_second(d: &Daemon, how: &str) {
    wait_until(how, Duration::from_secs(1), || d.status()["grants"] == 0);
}

fn kill_pid(pid: i64) {
    // SAFETY: plain kill(2) of a process this test's daemon started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

#[test]
fn ac24_a_grant_ends_with_its_run_by_close_by_a_crash_and_by_an_idle_close() {
    let d = daemon();
    let provider = fake(&d, "model");
    let (_, model) = keyless(&d, "Example proxy", &provider);
    let run = |name: &str| {
        let id = d.run_agent(name, "hello", json!({"model": model})).0;
        assert_eq!(d.status()["grants"], 1, "{name}");
        id
    };
    let closed = run("close");
    d.rpc("background.close", json!({"id": closed})).unwrap();
    no_grant_within_a_second(&d, "after close");
    d.wait_state(&closed, "closed");
    let crashed = run("crash");
    kill_pid(d.starts().last().unwrap()["pid"].as_i64().unwrap());
    no_grant_within_a_second(&d, "after a crash");
    d.wait_state(&crashed, "failed");

    let d = with_env(&[("MUYA_TEST_MODEL_LIMITS", "agent_idle_ms=2000")]);
    let provider = fake(&d, "model");
    let (_, model) = keyless(&d, "Example proxy", &provider);
    let idle = d.run_agent("idle", "hello", json!({"model": model})).0;
    assert_eq!(d.status()["grants"], 1);
    d.wait_state(&idle, "closed");
    no_grant_within_a_second(&d, "after an idle close");
}

#[test]
fn ac24_after_kill_9_of_muyad_the_old_pi_gets_no_model_answer_from_the_new_one() {
    let mut d = daemon();
    let provider = fake(&d, "model");
    let (id, model) = keyless(&d, "Example proxy", &provider);
    let request = rig::request(&format!("/m/{id}/chat/completions"));
    std::fs::write(d.standin("standin.json"), json!({"linger": request}).to_string()).unwrap();
    d.run_agent("old", "hello", json!({"model": model}));
    let old = d.starts()[0]["pid"].as_i64().unwrap();
    d.kill();
    // The record no longer names it, so the new daemon does not end it and it stays to call.
    let mut records = d.records();
    records[0]["pid"] = Value::Null;
    std::fs::write(d.state().join("background-agents.json"), records.to_string()).unwrap();
    d.restart();
    std::fs::remove_file(d.standin("standin.json")).unwrap();
    // A new grant opens the socket again.
    d.run_agent("new", "hello", json!({"model": model}));
    let lines = || -> Vec<Value> {
        let log = std::fs::read_to_string(d.standin("standin.log")).unwrap_or_default();
        log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|l| l["word"] == "LINGER").collect()
    };
    let (sent, seen) = (provider.of("request").len(), lines().len());
    wait_until("the old Pi to call the new daemon", SOON, || lines().len() > seen + 5);
    assert!(lines().iter().all(|l| l["status"] == "closed"), "{:?}", lines().last());
    assert_eq!(provider.of("request").len(), sent);
    kill_pid(old);
}

#[test]
fn ac49_an_agent_keeps_the_model_it_started_with() {
    let d = daemon();
    let (first, second) = (fake(&d, "first"), fake(&d, "second"));
    let (_, a) = keyless(&d, "First", &first);
    let (_, b) = keyless(&d, "Second", &second);
    d.set_default(&a);
    let (agent, _) = d.run_agent("one", "hello", json!({}));
    d.close(&agent);
    d.set_default(&b);
    d.ask(&agent, "again").unwrap();
    assert_eq!((first.of("request").len(), second.of("request").len()), (2, 0));
    assert_eq!((d.agent(&agent)["model"].as_str(), d.agent(&agent)["engine"].as_str()), (Some(a.as_str()), Some("pi")));
}

/// Claude and ChatGPT are both signed in, and the default is the provider's model.
fn refused(d: &Daemon, text: &str, what: &str) {
    let (claude, pi, agents) = (d.claude_starts(), d.starts().len(), d.agents().len());
    for request in [json!({}), json!({"engine": "pi"}), json!({"role": "worker"})] {
        assert_eq!(d.start_agent("refused", "hello", request.clone()).unwrap_err(), text, "{what} {request}");
    }
    assert_eq!((d.claude_starts(), d.starts().len(), d.agents().len()), (claude, pi, agents), "{what}");
}

fn sign_in_chatgpt(d: &Daemon) {
    std::fs::create_dir_all(d.pi_folder().join("agent")).unwrap();
    std::fs::write(d.pi_folder().join("agent/auth.json"), r#"{"openai":{"type":"oauth"}}"#).unwrap();
}

#[test]
fn ac50_ac30_a_custom_model_that_cannot_run_is_refused_and_nothing_else_takes_its_place() {
    let mut d = daemon();
    sign_in_chatgpt(&d);
    let provider = fake(&d, "model");
    d.set_up_vault();
    let (id, model) = keyed(&d, "Example proxy", &provider, json!({}));
    d.set_default(&model);
    let (agent, _) = d.run_agent("one", "hello", json!({}));
    d.close(&agent);

    d.rpc("vault.lock", json!({})).unwrap();
    refused(&d, muya_core::credstore::LOCKED_MSG, "locked");
    d.unlock();
    d.config("enable", json!({"id": id, "on": false})).unwrap();
    refused(&d, "Example proxy is switched off under Agents › Configuration.", "disabled");
    d.config("enable", json!({"id": id, "on": true})).unwrap();

    let file = d.state().join("agent-config.json");
    let good: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let mut planted = |d: &mut Daemon, change: &dyn Fn(&mut Value)| {
        let mut saved = good.clone();
        change(&mut saved["providers"][0]);
        d.kill();
        std::fs::write(&file, saved.to_string()).unwrap();
        d.restart();
        d.unlock();
    };
    planted(&mut d, &|p| p["approval"] = json!("pending"));
    // A proposal counts its seven days from its record.
    planted(&mut d, &|p| {
        p["approval"] = json!("pending");
        p["createdAt"] = json!(rig::now_ms());
    });
    refused(&d, &format!("{id} waits for your approval under Agents › Configuration."), "pending");
    planted(&mut d, &|p| p["baseUrl"] = json!("http://127.0.0.1:9/v1"));
    refused(&d, "Example proxy was changed outside Muya. Review it under Agents › Configuration.", "changed outside");
    planted(&mut d, &|p| p["id"] = json!("muya-planted-000000000009"));
    refused(&d, &format!("The model {MODEL} no longer exists. Choose another one."), "missing");
    // Without a vault entry: a record that was never given its key.
    planted(&mut d, &|p| {
        p["id"] = json!("muya-planted-000000000009");
        p["createdAt"] = json!(1);
    });
    d.set_default(&format!("muya-planted-000000000009/{MODEL}"));
    refused(&d, "Example proxy has no key. Enter it under Agents › Configuration.", "needs key");

    planted(&mut d, &|_| {});
    d.set_default(&model);
    // The socket cannot be opened.
    std::fs::create_dir_all(d.state().join("model.sock/in-the-way")).unwrap();
    refused(&d, "Muya could not open its model connection.", "socket");
    std::fs::remove_dir_all(d.state().join("model.sock")).unwrap();
    let app = d.pi_folder().join("app-1.11.0");
    std::fs::rename(&app, d.pi_folder().join("gone")).unwrap();
    refused(&d, "Pi is not installed. Install it on the Agents page first.", "no Pi");
    std::fs::rename(d.pi_folder().join("gone"), &app).unwrap();

    let sent = provider.of("request").len();
    d.config("remove", json!({"id": id})).unwrap();
    refused(&d, &format!("The model {MODEL} no longer exists. Choose another one."), "removed");
    // A closed agent whose provider was removed.
    assert_eq!(d.ask(&agent, "again").unwrap_err(), format!("The model {MODEL} no longer exists. Choose another one."));
    assert_eq!(provider.of("request").len(), sent);
}

#[test]
fn ac29_a_provider_in_use_names_its_agents_and_closes_them_on_request() {
    let d = daemon();
    let provider = fake(&d, "model");
    d.set_up_vault();
    let (id, model) = keyed(&d, "Example proxy", &provider, json!({}));
    let (agent, _) = d.run_agent("Sums", "hello", json!({"model": model}));
    assert_eq!(d.view_of(&id)["usedBy"], json!(["Sums"]));
    let in_use = "IN_USE: Still used by Sums. Close them first.";
    assert_eq!(d.config("remove", json!({"id": id})).unwrap_err(), in_use);
    assert_eq!(d.edit(&id, json!({"key": "another-dummy-key"})).unwrap_err(), in_use);
    assert_eq!((d.status()["grants"].clone(), d.agent(&agent)["state"].clone()), (json!(1), json!("idle")));
    d.config("remove", json!({"id": id, "closeAgents": true})).unwrap();
    assert_eq!(d.status()["grants"], 0);
    assert_eq!(d.view_of(&id), Value::Null);
    d.wait_state(&agent, "closed");
}

#[test]
fn ac52_an_exported_copy_of_the_key_reaches_no_pi_run() {
    let zshenv = format!("export EXAMPLE_KEY={KEY}\nexport SECOND_NAME={KEY}\n");
    let mut d = Daemon::start(Options { zshenv, ..Default::default() });
    let provider = fake(&d, "model");
    d.set_up_vault();
    let (id, model) = keyed(&d, "Example proxy", &provider, json!({}));
    d.edit(&id, json!({"provider": {"envNames": ["EXAMPLE_KEY", "PATH"]}})).unwrap();
    let names = |d: &Daemon, run: &str, model: &str| {
        let (agent, first) = d.run_agent(run, "ENV EXAMPLE_KEY", json!({"engine": "pi", "model": model}));
        let second = d.ask(&agent, "ENV SECOND_NAME").unwrap();
        let path = d.ask(&agent, "ENV PATH").unwrap();
        d.close(&agent);
        [first, second, path]
    };
    let gone = ["not set", "not set", "set"];
    assert_eq!(names(&d, "custom", &model), gone);
    assert_eq!(names(&d, "chatgpt", "openai/example-large"), gone);
    assert!(d.view_of(&id)["envNames"].as_array().unwrap().contains(&json!("SECOND_NAME")));
    d.restart();
    assert!(d.locked());
    assert_eq!(names(&d, "after", "openai/example-large"), gone);
}

#[test]
fn ac60_models_json_keeps_other_entries_and_only_muyas_current_ones() {
    let d = daemon();
    let provider = fake(&d, "model");
    let at = d.pi_folder().join("agent/models.json");
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let theirs = json!({"baseUrl": "http://127.0.0.1:9/v1", "api": "openai-completions", "apiKey": "x", "models": [{"id": "m1"}]});
    std::fs::write(&at, json!({"providers": {"fake": theirs, "muya-old-000000000000": theirs}}).to_string()).unwrap();
    let (id, model) = keyless(&d, "Example proxy", &provider);
    let entries = || serde_json::from_slice::<Value>(&std::fs::read(&at).unwrap()).unwrap()["providers"].clone();
    let (agent, _) = d.run_agent("one", "hello", json!({"model": model}));
    let now = entries();
    assert_eq!(now.as_object().unwrap().len(), 2, "{now}");
    assert_eq!(now["fake"], theirs);
    assert_eq!((now[&id]["apiKey"].as_str(), now[&id]["baseUrl"].as_str()), (Some("$MUYA_MODEL_RUN"), Some(format!("https://muya.invalid/m/{id}").as_str())));
    d.close(&agent);
    d.config("remove", json!({"id": id})).unwrap();
    d.run_agent("two", "hello", json!({"engine": "pi", "model": "openai/example-large"}));
    assert_eq!(entries(), json!({"fake": theirs}));
}

#[test]
fn ac62_a_custom_model_never_runs_with_claude() {
    let mut d = daemon();
    let provider = fake(&d, "model");
    let (_, model) = keyless(&d, "Example proxy", &provider);
    let claude = json!({"engine": "claude", "model": model});
    assert_eq!(d.start_agent("app", "hello", claude.clone()).unwrap_err(), ONLY_PI);
    let (said, failed) = d.tool("start_background_agent", json!({"name": "tab", "task": "hello", "cwd": d.work(), "engine": "claude", "model": model}));
    assert!(failed && said.contains(ONLY_PI), "{said}");
    assert_eq!(d.rpc("background.role.set", json!({"id": "worker", "claudeModel": model})).unwrap_err(), ONLY_PI);
    assert!(d.agents().is_empty() && d.starts().is_empty() && d.claude_starts() == 0);

    let (plain, _) = d.run_agent("plain", "hello", json!({"model": model}));
    let (role, _) = d.run_agent("role", "hello", json!({"model": model, "role": "worker"}));
    for id in [&plain, &role] {
        assert_eq!(d.agent(id)["engine"], "pi");
        d.close(id);
    }
    // A record that holds the pair, as an edited file would.
    d.kill();
    let mut records = d.records();
    records[0]["engine"] = json!("claude");
    let id = records[0]["id"].as_str().unwrap().to_string();
    std::fs::write(d.state().join("background-agents.json"), records.to_string()).unwrap();
    d.restart();
    let starts = d.starts().len();
    assert_eq!(d.ask(&id, "again").unwrap_err(), ONLY_PI);
    assert_eq!((d.starts().len(), d.claude_starts()), (starts, 0));
}

#[test]
fn ac53_pi_never_works_in_or_above_muyas_state_folder() {
    let mut d = daemon();
    let provider = fake(&d, "model");
    let (_, model) = keyless(&d, "Example proxy", &provider);
    let inside = d.state().join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let link = d.path("link");
    std::os::unix::fs::symlink(d.state(), &link).unwrap();
    let folders = [d.state(), inside.clone(), d.state().parent().unwrap().to_path_buf(), d.home(), link, d.state().to_string_lossy().to_uppercase().into()];
    let mut own = 0;
    for folder in folders.iter().filter(|f| f.is_dir()) {
        for permission in ["auto", "ask"] {
            let e = d.start_agent("one", "hello", json!({"model": model, "cwd": folder, "permission": permission})).unwrap_err();
            assert!(e.starts_with("Pi cannot work in this folder"), "{folder:?}: {e}");
            own += e.contains("Muya's own files") as usize;
        }
    }
    assert!(own > 0 && d.starts().is_empty());
    // Every role that only reads, whatever is asked.
    let e = d.start_agent("reads", "hello", json!({"model": model, "cwd": d.state(), "role": "planner", "permission": "bypass"})).unwrap_err();
    assert!(e.starts_with("Pi cannot work in this folder"), "{e}");
    let (agent, _) = d.run_agent("home", "hello", json!({"model": model, "cwd": d.home(), "permission": "bypass"}));
    d.close(&agent);

    // Opened again: the record holds such a folder.
    for permission in ["auto", "ask"] {
        d.kill();
        let mut records = d.records();
        records[0]["cwd"] = json!(std::fs::canonicalize(&inside).unwrap());
        records[0]["permission"] = json!(permission);
        std::fs::write(d.state().join("background-agents.json"), records.to_string()).unwrap();
        d.restart();
        let starts = d.starts().len();
        let e = d.ask(&agent, "again").unwrap_err();
        assert!(e.contains("Muya's own files") || e.contains("sign-ins"), "{e}");
        assert_eq!(d.starts().len(), starts);
    }
}

/// The rule by itself: the sandbox and the sign-in rule of the entry condition would refuse most of these first.
#[test]
fn ac53_the_folder_rule_covers_a_state_folder_outside_the_private_places() {
    let d = daemon();
    let dir = tempfile::Builder::new().prefix("mf").tempdir_in("/tmp").unwrap();
    let state = dir.path().join("support/state");
    std::fs::create_dir_all(state.join("inside")).unwrap();
    std::fs::create_dir_all(dir.path().join("support/beside")).unwrap();
    use muya_core::background::sandbox::overlaps;
    for folder in [state.clone(), state.join("inside"), dir.path().join("support"), dir.path().to_path_buf(), PathBuf::from("/"), PathBuf::from("/System/Volumes/Data")] {
        assert!(overlaps(&state, &folder), "{folder:?}");
    }
    assert!(!overlaps(&state, &dir.path().join("support/beside")) && !overlaps(&state, &d.work()));
}

#[test]
fn ac23_without_a_provider_a_pi_start_is_as_before() {
    let d = daemon();
    sign_in_chatgpt(&d);
    d.run_agent("one", "ENV PATH", json!({"engine": "pi", "model": "openai/example-large", "permission": "auto"}));
    let start = d.starts()[0].clone();
    let argv: Vec<&str> = start["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    let after = |flag: &str| argv[argv.iter().position(|a| *a == flag).unwrap() + 1];
    // Every agent has `request_tools`, so Pi's MCP client, itself one of its extensions, always stays on.
    let flags: Vec<&str> = argv.iter().copied().filter(|a| a.starts_with("--")).collect();
    assert_eq!(flags, ["--mode", "--no-skills", "--no-prompt-templates", "--no-themes", "--no-approve", "--offline", "--extension", "--session-dir", "--session-id", "--tools", "--system-prompt", "--no-context-files", "--model"]);
    assert_eq!((after("--extension").ends_with("/pi/gate.js"), after("--model")), (true, "openai/example-large"));
    assert_eq!(start["node"], json!([]));
    let env: Vec<&str> = start["env"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    for name in ["MUYA_BACKGROUND", "MUYA_PERMISSION", "MUYA_SANDBOX", "MUYA_SANDBOX_TMP", "PI_CODING_AGENT_DIR", "HOME", "PATH"] {
        assert!(env.contains(&name), "{name} of {env:?}");
    }
    let new: Vec<&&str> = env.iter().filter(|n| n.starts_with("MUYA_MODEL") || n.eq_ignore_ascii_case("no_proxy")).collect();
    assert!(new.is_empty(), "{new:?}");
    assert!(!d.pi_folder().join("agent/models.json").exists() && !d.pi_folder().join("model_fetch.js").exists() && !d.state().join("model.sock").exists());
}

#[test]
fn ac13_a_run_with_a_grant_gets_the_socket_the_exception_list_and_no_debugger() {
    let d = Daemon::start(Options { zshenv: "export NO_PROXY=internal.example.test\n".into(), ..Default::default() });
    let provider = fake(&d, "model");
    let (_, model) = keyless(&d, "Example proxy", &provider);
    let both = format!("TOOL bash {}", json!({"command": "echo \"$NO_PROXY|$no_proxy|$MUYA_MODEL_RUN\""}));
    let (_, reply) = d.run_agent("one", &both, json!({"model": model}));
    assert_eq!(reply, "tool said: internal.example.test,muya.invalid|internal.example.test,muya.invalid|1\n");
    let start = d.starts()[0].clone();
    assert_eq!(start["node"], json!(["--disable-sigusr1"]));
    let argv: Vec<&str> = start["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    let loaded: Vec<&str> = argv.windows(2).filter(|w| w[0] == "--extension").map(|w| w[1].rsplit('/').next().unwrap()).collect();
    assert_eq!(loaded, ["model_fetch.js", "gate.js"]);
}

#[test]
fn ac69_a_start_with_a_needs_key_provider_is_refused() {
    let d = daemon();
    let provider = fake(&d, "model");
    d.set_up_vault();
    let id = d.provider("Example proxy", &url(&provider), json!({}), json!({}));
    let e = d.start_agent("one", "hello", json!({"model": format!("{id}/{MODEL}")})).unwrap_err();
    assert_eq!(e, "Example proxy has no key. Enter it under Agents › Configuration.");
    assert!(d.starts().is_empty() && provider.log().is_empty());
}

#[test]
fn ac71_after_a_refused_change_while_locked_a_run_reaches_the_old_address_with_the_old_key() {
    let d = daemon();
    let (provider, other) = (fake(&d, "model"), fake(&d, "other"));
    d.set_up_vault();
    let (id, model) = keyed(&d, "Example proxy", &provider, json!({}));
    d.rpc("vault.lock", json!({})).unwrap();
    let e = d.edit(&id, json!({"provider": {"baseUrl": url(&other)}, "key": "new-dummy-key"})).unwrap_err();
    assert!(e.starts_with("VAULT_LOCKED: "), "{e}");
    d.unlock();
    d.run_agent("one", "hello", json!({"model": model}));
    assert_eq!(provider.of("request")[0]["headers"]["authorization"], format!("Bearer {KEY}"));
    assert!(other.log().is_empty());
}

/// The real profile of a sandboxed Pi agent, with the state folder where a release has it.
#[test]
fn ac53_the_sandbox_closes_muyas_state_files_and_leaves_the_work_folder_open() {
    let dir = rig::short_dir();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (home, work) = (root.join("home"), root.join("work"));
    let state = home.join("Library/Application Support/Muya");
    let pi = state.join("pi");
    for folder in [&work, &pi.join("agent"), &pi.join("tmp")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let files = ["agent-config.json", "background-roles.json", "background-agents.json", "pi/agent/models.json"].map(|f| state.join(f));
    for f in &files {
        std::fs::write(f, "before").unwrap();
    }
    let profile = muya_core::background::sandbox::profile(&home, &work, &pi, &pi.join("tmp"), true);
    let allowed = |command: &str, file: &Path| {
        let run = std::process::Command::new("/usr/bin/sandbox-exec").args(["-p", &profile, "/bin/sh", "-c", command, "sh"]).arg(file).output().unwrap();
        run.status.success()
    };
    for f in &files {
        for command in ["cat \"$1\"", "echo after > \"$1\"", "echo after > new && mv new \"$1\""] {
            assert!(!allowed(&format!("cd '{}' && {command}", work.display()), f), "{command} {f:?}");
        }
        assert_eq!(std::fs::read_to_string(f).unwrap(), "before");
    }
    let own = work.join("own.txt");
    assert!(allowed("echo after > \"$1\"", &own) && std::fs::read_to_string(&own).unwrap() == "after\n");
}
