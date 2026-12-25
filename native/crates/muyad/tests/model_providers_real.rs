//! The real Pi (docs/prd-agent-model-providers.md): through `muyad` and its manager, and, where the times of the stream
//! count, over Pi's own RPC lines with the process as the manager builds it.
//! MUYA_TEST_PI=<app-1.11.0>, `--ignored --test-threads=1 --nocapture`.
#![cfg(feature = "test-hooks")]

mod common;
#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use muya_core::background::manager::Wanted;
use daemon::{Daemon, Options};
use muya_core::background::model_proxy::{Api, ModelProxy, ShellProxy};
use muya_core::background::pi::{ModelAccess, Spec};
use muya_core::background::providers::{Config, Providers};
use muya_core::credstore::CredStore;
use muya_core::background::pi_setup::{PiHome, VERSION};
use muya_core::background::worker::Engine;
use muya_core::background::Permission;
use rig::*;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TURN: Duration = Duration::from_secs(60);

fn provider_of(api: Api) -> &'static str {
    match api {
        Api::Completions => "muya-example-7f3a91c04b2d",
        Api::Responses => "muya-second-0b52d6e8f713",
        Api::Messages => "muya-third-c94e07a1d865",
    }
}

/// How Pi is led to the provider.
#[derive(Clone, Copy)]
enum Way<'a> {
    /// Through the socket. `socket` off = the negative case: everything else as Muya sets it.
    Muya { proxy: &'a Proxy, port: u16, socket: bool, no_proxy: bool, https_proxy: Option<&'a str> },
    /// The comparison: the provider's plain address in models.json, no grant.
    Loopback { port: u16 },
}

fn compat(api: Api) -> Value {
    match api {
        Api::Completions => json!({"supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": false, "maxTokensField": "max_tokens",
            "supportsUsageInStreaming": true, "supportsFinishReason": true, "supportsStrictMode": false}),
        Api::Responses => json!({"supportsDeveloperRole": true, "supportsLongCacheRetention": false, "supportsMaxOutputTokens": true}),
        Api::Messages => json!({"supportsLongCacheRetention": false, "supportsEagerToolInputStreaming": false}),
    }
}

/// The providers of a daemon whose one record is this provider, without a key.
fn providers(root: &Path, proxy: &Proxy, format: (Api, &str, &str), port: u16) -> Arc<Providers> {
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let id = provider_of(format.0);
    let record = json!({"id": id, "name": "Example proxy", "approval": "approved", "enabled": true, "api": format.1,
        "baseUrl": format!("http://127.0.0.1:{port}{}", format.2), "auth": "none", "network": "auto", "source": "manual",
        "models": [{"id": MODEL, "name": MODEL, "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "images": false}], "createdAt": 1, "changedAt": 1});
    std::fs::write(state.join("agent-config.json"), json!({"schema": 1, "providers": [record]}).to_string()).unwrap();
    Providers::open(Config {
        state_dir: state,
        audit_dir: root.join("audit"),
        vault: Arc::new(CredStore::default()),
        proxy: proxy.proxy.clone() as Arc<ModelProxy>,
        shell: Box::new(ShellProxy::default),
        login: Box::new(Vec::new),
        claude: Box::new(|| Value::Null),
        changed: Box::new(|| {}),
    })
}

/// Pi with Muya's gate and sandbox, as the manager has `Spec` start it, in a throwaway home.
fn pi(dir: &tempfile::TempDir, format: (Api, &str, &str), way: Way) -> Rpc {
    common::fake_home();
    let app = std::env::var("MUYA_TEST_PI").expect("MUYA_TEST_PI = the folder of an installed Pi");
    let root = dir.path().join(format!("run-{}", std::fs::read_dir(dir.path()).unwrap().count()));
    let (home, project) = (root.join("pi"), root.join("project"));
    std::fs::create_dir_all(home.join("agent")).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::os::unix::fs::symlink(&app, home.join(format!("app-{VERSION}"))).unwrap();
    let id = provider_of(format.0);
    let mut wanted = Wanted { cwd: project.to_string_lossy().into_owned(), model: format!("{id}/{MODEL}"), permission: Permission::Auto, ..Default::default() };
    match way {
        Way::Muya { proxy, port, .. } => {
            let providers = providers(&root, proxy, format, port);
            let grant = providers.grant(id, MODEL, "run-1", "").unwrap();
            wanted.access = Some(ModelAccess::new(grant, proxy.proxy.socket(), id, MODEL, format.1));
            wanted.providers = Some(providers);
        }
        Way::Loopback { port } => {
            let entry = json!({"name": id, "baseUrl": format!("http://127.0.0.1:{port}{}", format.2), "api": format.1, "apiKey": "x", "compat": compat(format.0),
                "models": [{"id": MODEL, "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "input": ["text"]}]});
            std::fs::write(home.join("agent/models.json"), json!({"providers": {id: entry}}).to_string()).unwrap();
        }
    }
    let mut spec = Spec::for_user(PiHome::new(&home), &wanted).unwrap();
    // Nothing of the login environment but what finds the programs: no key and no proxy of whoever runs this.
    spec.env.retain(|(k, _)| ["PATH", "LANG", "TMPDIR", "SHELL", "USER", "PI_CODING_AGENT_DIR", "MUYA_BACKGROUND", "MUYA_MODEL_SOCKET", "MUYA_MODEL_RUN"].contains(&k.as_str()));
    spec.env.push(("HOME".into(), root.to_string_lossy().into_owned()));
    let mut launch = spec.launch("00000000-0000-4000-8000-000000000061", false);
    if let Way::Muya { socket, no_proxy, https_proxy, .. } = way {
        if !socket {
            launch.env.retain(|(k, _)| k != "MUYA_MODEL_SOCKET");
        }
        if no_proxy {
            launch.env.extend([("no_proxy".to_string(), "muya.invalid".to_string()), ("NO_PROXY".to_string(), "muya.invalid".to_string())]);
        }
        if let Some(p) = https_proxy {
            launch.env.push(("HTTPS_PROXY".into(), p.into()));
        }
    }
    let mut rpc = Rpc::start(&launch.argv, &project, &launch.env);
    if let Some(bind) = launch.on_spawn.take() {
        bind(rpc.pid());
    }
    rpc.ready();
    // The grant lives with the spec; it must outlast this function.
    std::mem::forget(spec);
    rpc
}

/// Pi says it uses what Muya wrote for it, in the four fields the manager compares.
fn bound(mut rpc: Rpc, format: (Api, &str, &str)) -> Rpc {
    rpc.send(json!({"id": "s", "type": "get_state"}));
    let (_, v) = rpc.wait("get_state", TURN, |v| v["command"] == "get_state").unwrap();
    let m = &v["data"]["model"];
    assert_eq!((m["provider"].as_str(), m["id"].as_str(), m["api"].as_str()), (Some(provider_of(format.0)), Some(MODEL), Some(format.1)), "{v}");
    rpc
}

/// A step that failed: its name in §10 and why.
type Failed = (&'static str, String);

/// The partial answer of each format, after which the provider says nothing more.
fn silent_after_a_start(api: Api) -> Value {
    let named = |kind: &str, mut v: Value| {
        v["type"] = kind.into();
        format!("event: {kind}\ndata: {v}")
    };
    let (path, events) = match api {
        Api::Completions => (
            "/v1/chat/completions",
            vec![json!({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "m1", "choices": [{"index": 0, "delta": {"role": "assistant", "content": "partial"}, "finish_reason": null}]}).to_string()],
        ),
        Api::Responses => (
            "/v1/responses",
            vec![
                named("response.created", json!({"response": {"id": "resp_x"}})),
                named("response.output_item.added", json!({"output_index": 0, "item": {"type": "message", "id": "msg_x", "role": "assistant", "content": []}})),
                named("response.content_part.added", json!({"output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}})),
                named("response.output_text.delta", json!({"output_index": 0, "content_index": 0, "delta": "partial"})),
            ],
        ),
        Api::Messages => (
            "/v1/messages",
            vec![
                named("message_start", json!({"message": {"id": "msg_x", "type": "message", "role": "assistant", "model": "m1", "content": [], "usage": {"input_tokens": 1, "output_tokens": 1}}})),
                named("content_block_start", json!({"index": 0, "content_block": {"type": "text", "text": ""}})),
                named("content_block_delta", json!({"index": 0, "delta": {"type": "text_delta", "text": "partial"}})),
            ],
        ),
    };
    json!([{"path": path, "events": events, "then": "hang"}])
}

/// The four steps of AC-61 one way; what was measured.
fn four_steps(dir: &tempfile::TempDir, format: (Api, &str, &str), proxy: Option<&Proxy>) -> Result<String, Failed> {
    let tag = format!("{}-{}", format.1, if proxy.is_some() { "socket" } else { "loopback" });
    let start = |provider: &Provider| {
        let way = match proxy {
            Some(proxy) => Way::Muya { proxy, port: provider.port, socket: true, no_proxy: false, https_proxy: None },
            None => Way::Loopback { port: provider.port },
        };
        bound(pi(dir, format, way), format)
    };

    let provider = Provider::start(dir.path(), &tag, None);
    let mut rpc = start(&provider);
    // Long enough for a stream of many pieces.
    let echo = "from-tool ".repeat(20);
    rpc.say(&format!("TOOL bash {}", json!({"command": format!("echo {echo}")})));
    let turn = rpc.turn(TURN);
    let step = if provider.of("request").is_empty() { "connect" } else { "stream" };
    let (first, answer) = turn.map_err(|e| (step, e))?;
    if !text(&answer).contains(&format!("tool said: {}", echo.trim_end())) || provider.of("request").len() != 2 {
        return Err((step, format!("{} requests, answer {answer}", provider.of("request").len())));
    }
    let last = provider.of("event").last().and_then(|e| e["t"].as_u64()).unwrap_or(0);
    let lead = match first {
        Some(t) if t < last => last - t,
        _ => return Err(("stream", format!("first text at {first:?}, the provider's last event at {last}"))),
    };
    rpc.say("again");
    let (_, answer) = rpc.turn(TURN).map_err(|e| ("second turn", e))?;
    if !text(&answer).starts_with("again tools=") || !text(&answer).ends_with("users=2") {
        return Err(("second turn", answer.to_string()));
    }
    drop(rpc);

    let silent = Provider::start(dir.path(), &format!("{tag}-stop"), Some(silent_after_a_start(format.0)));
    let mut rpc = start(&silent);
    rpc.say("hello");
    rpc.wait("the first text", TURN, |v| v["assistantMessageEvent"]["type"] == "text_delta").map_err(|e| ("stop", e))?;
    std::thread::sleep(Duration::from_millis(500));
    if !silent.of("close").is_empty() {
        return Err(("stop", "the connection closed before the stop".into()));
    }
    let at = now_ms();
    rpc.send(json!({"type": "abort"}));
    let end = std::time::Instant::now() + Duration::from_secs(10);
    let close = loop {
        if let Some(close) = silent.of("close").into_iter().next() {
            break close;
        }
        if std::time::Instant::now() > end {
            return Err(("stop", "the provider's connection stayed open".into()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let after = close["t"].as_u64().unwrap_or(0).saturating_sub(at);
    if close["by"] != "peer" || after > 1000 {
        return Err(("stop", format!("closed by {} after {after} ms", close["by"])));
    }
    Ok(format!("tool call and answer done; first text {lead} ms before the provider's last event; second turn done; stop closed the provider's connection after {after} ms"))
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn the_real_pi_streams_stops_and_goes_on_through_the_socket_in_all_three_formats() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let mut failed = vec![];
    for format in FORMATS {
        // Both ways, whatever the first says: the comparison tells the rig from the socket (§10).
        let socket = four_steps(&dir, format, Some(&proxy));
        let loopback = four_steps(&dir, format, None);
        for (way, result) in [("socket", &socket), ("loopback", &loopback)] {
            match result {
                Ok(measured) => println!("{} over {way}: {measured}", format.1),
                Err((step, why)) => failed.push(format!("{} over {way}: step \"{step}\" failed: {why}", format.1)),
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An HTTP proxy that only writes down who came and what was asked.
fn recorder() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let _ = c.set_read_timeout(Some(Duration::from_secs(1)));
            let n = c.read(&mut buf).unwrap_or(0);
            into.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_string());
        }
    });
    (url, seen)
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn without_the_socket_the_real_pi_reaches_neither_the_provider_nor_an_http_proxy() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    for format in FORMATS {
        let provider = Provider::start(dir.path(), format.1, None);
        let (url, seen) = recorder();
        let way = Way::Muya { proxy: &proxy, port: provider.port, socket: false, no_proxy: true, https_proxy: Some(&url) };
        let mut rpc = bound(pi(&dir, format, way), format);
        rpc.say("hello");
        // Pi tries again by itself before it gives up.
        let (first, answer) = rpc.turn(Duration::from_secs(120)).unwrap();
        assert!(first.is_none() && answer["stopReason"] == "error", "{}: {answer}", format.1);
        println!("{} without the socket: {}; provider log {} lines, proxy {} connections", format.1, answer["errorMessage"], provider.log().len(), seen.lock().unwrap().len());
        assert!(provider.log().is_empty(), "{}: {:?}", format.1, provider.log());
        assert!(seen.lock().unwrap().is_empty(), "{}: {:?}", format.1, seen.lock().unwrap());
    }
    // The control of the recorder: without the exception even the name goes to the HTTP proxy.
    let (url, seen) = recorder();
    let way = Way::Muya { proxy: &proxy, port: 9, socket: false, no_proxy: false, https_proxy: Some(&url) };
    let mut rpc = bound(pi(&dir, FORMATS[0], way), FORMATS[0]);
    rpc.say("hello");
    wait_until("Pi to come to the HTTP proxy", TURN, || !seen.lock().unwrap().is_empty());
    println!("without the exception list the proxy received: {}", seen.lock().unwrap()[0]);
    assert!(seen.lock().unwrap()[0].contains("muya.invalid"));
}

fn real(zshenv: String) -> Daemon {
    let app = std::env::var("MUYA_TEST_PI").expect("MUYA_TEST_PI = the folder of an installed Pi");
    Daemon::start(Options { real_pi: Some(app), zshenv, ..Default::default() })
}

/// A provider without a key on a fake provider, and `<id>/<model>`.
fn keyless(d: &Daemon, format: (Api, &str, &str), port: u16, more: Value) -> (String, String) {
    let mut record = json!({"api": format.1, "auth": "none"});
    daemon::merge(&mut record, more);
    let id = d.provider("Example proxy", &format!("http://127.0.0.1:{port}{}", format.2), record, json!({}));
    let model = format!("{id}/{MODEL}");
    (id, model)
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac61_through_the_manager_a_turn_a_stop_and_a_second_turn_in_all_three_formats() {
    for format in FORMATS {
        let d = real(String::new());
        let provider = Provider::start(d.dir.path(), "model", None);
        let (_, model) = keyless(&d, format, provider.port, json!({}));
        let task = format!("TOOL bash {}", json!({"command": "echo from-tool"}));
        let (agent, reply) = d.run_agent("one", &task, json!({"engine": "pi", "model": model}));
        assert!(reply.starts_with("tool said: from-tool"), "{}: step \"connect\" or \"stream\": {reply} {}", format.1, d.agent(&agent)["error"]);
        let second = d.ask(&agent, "again").unwrap();
        assert!(second.starts_with("again tools=") && second.ends_with("users=2"), "{}: step \"second turn\": {second}", format.1);
        d.close(&agent);

        let silent = Provider::start(d.dir.path(), "silent", Some(silent_after_a_start(format.0)));
        let (_, model) = keyless(&d, format, silent.port, json!({}));
        let agent = d.start_agent("stopped", "hello", json!({"model": model})).unwrap()["id"].as_str().unwrap().to_string();
        wait_until("the stream", TURN, || !silent.of("event").is_empty());
        std::thread::sleep(Duration::from_millis(500));
        assert!(silent.of("close").is_empty());
        let at = now_ms();
        d.rpc("background.stop", json!({"id": agent})).unwrap();
        wait_until("step \"stop\"", Duration::from_secs(10), || !silent.of("close").is_empty());
        let close = silent.of("close")[0].clone();
        assert!(close["by"] == "peer" && close["t"].as_u64().unwrap() <= at + 1000, "{}: step \"stop\": {close} after {at}", format.1);
        d.wait_state(&agent, "idle");
        println!("{} through the manager: turn, stop ({} ms) and second turn done", format.1, close["t"].as_u64().unwrap().saturating_sub(at));
    }
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac13_the_real_pi_keeps_an_http_proxy_of_the_shell_out_of_a_direct_provider() {
    let (url, seen) = recorder();
    let d = real(format!("export HTTP_PROXY={url}\nexport HTTPS_PROXY={url}\n"));
    let provider = Provider::start(d.dir.path(), "model", None);
    let (_, model) = keyless(&d, FORMATS[0], provider.port, json!({"network": "direct"}));
    let (_, reply) = d.run_agent("one", "hello", json!({"model": model}));
    assert!(reply.starts_with("hello tools="), "{reply}");
    assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac18_the_real_pi_evaluates_no_text_of_a_provider() {
    let d = real(String::new());
    let provider = Provider::start(d.dir.path(), "model", None);
    d.set_up_vault();
    let id = d.provider("!touch pwned $HOME", &format!("http://127.0.0.1:{}/v1", provider.port), json!({"auth": "none", "headerNames": ["x-team"]}), json!({"headers": {"x-team": "$HOME!x"}}));
    let (_, reply) = d.run_agent("one", "hello", json!({"model": format!("{id}/{MODEL}")}));
    assert!(reply.starts_with("hello tools="), "{reply}");
    let text = std::fs::read_to_string(d.pi_folder().join("agent/models.json")).unwrap();
    assert!(!text.contains("pwned $HOME") && !text.contains("$HOME!x"), "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["providers"][&id]["apiKey"], "$MUYA_MODEL_RUN");
    let made = std::process::Command::new("/usr/bin/find").args([d.dir.path(), &PathBuf::from(std::env::var_os("TMPDIR").unwrap_or_else(|| "/tmp".into()))]).args(["-name", "pwned*"]).output().unwrap();
    assert!(made.stdout.is_empty(), "{}", String::from_utf8_lossy(&made.stdout));
    assert_eq!(provider.of("request")[0]["headers"]["x-team"], "$HOME!x");
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac51_no_shell_command_of_the_real_pi_gets_a_model_answer_from_the_socket() {
    let d = real(String::new());
    let provider = Provider::start(d.dir.path(), "model", None);
    let (id, model) = keyless(&d, FORMATS[0], provider.port, json!({}));
    let socket = d.state().join("model.sock");
    let command = format!(
        "curl -s -m 5 --unix-socket '{}' http://muya.invalid/m/{id}/chat/completions -H 'content-type: application/json' -d '{}' -w ' http=%{{http_code}}'; echo \" rc=$?\"",
        socket.display(),
        json!({"model": MODEL, "messages": [{"role": "user", "content": "FROM-THE-SHELL"}]})
    );
    for (mode, tool) in [("auto", "bash"), ("ask", "bash"), ("bypass", "bash"), ("auto", "bash_outside")] {
        let task = format!("TOOL {tool} {}", json!({"command": command}));
        let agent = d.start_agent(&format!("{mode}-{tool}"), &task, json!({"model": model, "permission": mode})).unwrap()["id"].as_str().unwrap().to_string();
        let end = std::time::Instant::now() + TURN;
        let done = loop {
            let a = d.agent(&agent);
            if let Some(ask) = a["asks"].as_array().and_then(|q| q.first()) {
                d.rpc("background.answer", json!({"id": agent, "askId": ask["id"], "allow": true})).unwrap();
            }
            if a["state"] == "idle" {
                break a;
            }
            assert!(std::time::Instant::now() < end, "{mode} {tool}: {a}");
            std::thread::sleep(Duration::from_millis(50));
        };
        let reply = done["lastReply"].as_str().unwrap();
        println!("{mode} {tool}: {reply}");
        // The command ran and got no status line.
        assert!(reply.starts_with("tool said: ") && reply.contains("http=000") && !reply.contains("chat.completion"), "{mode} {tool}: {reply}");
        d.close(&agent);
    }
    // Only the agents' own requests arrived: none that the command wrote.
    let own = provider.of("request");
    let from_shell = |r: &Value| serde_json::from_str::<Value>(r["body"].as_str().unwrap_or_default()).map_or(r["body"].clone(), |b| b)["messages"][0]["content"] == "FROM-THE-SHELL";
    assert!(own.len() == 8 && !own.iter().any(from_shell), "{own:?}");
}

#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac70_a_bare_model_name_still_reaches_the_signed_in_provider() {
    let d = real(String::new());
    let (custom, signed) = (Provider::start(d.dir.path(), "custom", None), Provider::start(d.dir.path(), "signed", None));
    std::fs::create_dir_all(d.pi_folder().join("agent")).unwrap();
    let theirs = json!({"providers": {"fake": {"baseUrl": format!("http://127.0.0.1:{}/v1", signed.port), "api": "openai-completions", "apiKey": "x", "models": [{"id": "m1"}]}}});
    std::fs::write(d.pi_folder().join("agent/models.json"), theirs.to_string()).unwrap();
    d.provider("Example proxy", &format!("http://127.0.0.1:{}/v1", custom.port), json!({"auth": "none", "models": [{"id": "m1"}, {"id": "fake/m1"}]}), json!({}));
    for (n, model) in ["m1", "fake/m1"].into_iter().enumerate() {
        let (_, reply) = d.run_agent(&format!("bare-{n}"), "hello", json!({"engine": "pi", "model": model}));
        assert!(reply.starts_with("hello tools="), "{model}: {reply}");
        assert_eq!((signed.of("request").len(), custom.of("request").len()), (n + 1, 0), "{model}");
    }
}

/// Every id Muya gives out starts with `muya-` (`ac19_ids`), and no provider Pi knows does.
#[test]
#[ignore = "needs an installed Pi 1.11.0"]
fn ac19_no_provider_that_pi_knows_has_an_id_of_muyas_form() {
    let app = std::env::var("MUYA_TEST_PI").expect("MUYA_TEST_PI = the folder of an installed Pi");
    let list = std::fs::read_to_string(Path::new(&app).join("node_modules/@earendil-works/pi-ai/dist/models.generated.js")).unwrap();
    let known: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_prefix('"')?.split_once("\": ")).filter(|(_, rest)| rest.contains("_MODELS")).map(|(name, _)| name).collect();
    assert!(known.len() > 20 && known.contains(&"openai"), "{known:?}");
    assert!(!known.iter().any(|name| name.starts_with("muya-")), "{known:?}");
}
