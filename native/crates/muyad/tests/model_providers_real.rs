//! AC-61 with the real Pi (docs/prd-agent-model-providers.md): a hand-written models.json and a grant until the manager has
//! providers (§10); repeated on the finished proxy. MUYA_TEST_PI=<app-1.11.0>, `--ignored --test-threads=1 --nocapture`.

#[path = "common/model_rig.rs"]
mod rig;

use muya_core::background::manager::Wanted;
use muya_core::background::model_proxy::{Api, Grant};
use muya_core::background::pi::Spec;
use muya_core::background::pi_setup::{PiHome, VERSION};
use muya_core::background::worker::Engine;
use muya_core::background::Permission;
use rig::*;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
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
    /// Through the socket. `socket` off = the negative case: everything else as Muya would set it.
    Muya { proxy: &'a Proxy, socket: bool, no_proxy: bool, https_proxy: Option<&'a str> },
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

/// Pi with Muya's gate and sandbox, as `Spec` starts it, in a throwaway home.
fn pi(dir: &tempfile::TempDir, format: (Api, &str, &str), way: Way) -> Rpc {
    let app = std::env::var("MUYA_TEST_PI").expect("MUYA_TEST_PI = the folder of an installed Pi");
    let root = dir.path().join(format!("run-{}", std::fs::read_dir(dir.path()).unwrap().count()));
    let (home, project) = (root.join("pi"), root.join("project"));
    std::fs::create_dir_all(home.join("agent")).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::os::unix::fs::symlink(&app, home.join(format!("app-{VERSION}"))).unwrap();
    let id = provider_of(format.0);
    let (base, key) = match way {
        Way::Muya { .. } => (format!("https://muya.invalid/m/{id}"), "$MUYA_MODEL_RUN"),
        Way::Loopback { port } => (format!("http://127.0.0.1:{port}{}", format.2), "x"),
    };
    let entry = json!({"name": id, "baseUrl": base, "api": format.1, "apiKey": key, "compat": compat(format.0),
        "models": [{"id": MODEL, "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "input": ["text"]}]});
    std::fs::write(home.join("agent/models.json"), json!({"providers": {id: entry}}).to_string()).unwrap();
    let wanted = Wanted { cwd: project.to_string_lossy().into_owned(), model: format!("{id}/{MODEL}"), permission: Permission::Auto, ..Default::default() };
    let mut spec = Spec::for_user(PiHome::new(&home), &wanted).unwrap();
    // Nothing of the login environment but what finds the programs: no key and no proxy of whoever runs this.
    spec.env.retain(|(k, _)| ["PATH", "LANG", "TMPDIR", "SHELL", "USER", "PI_CODING_AGENT_DIR", "MUYA_BACKGROUND"].contains(&k.as_str()));
    spec.env.push(("HOME".into(), root.to_string_lossy().into_owned()));
    let mut launch = spec.launch("00000000-0000-4000-8000-000000000061", false);
    if let Way::Muya { proxy, socket, no_proxy, https_proxy } = way {
        // Before the gate's, as §7.6 has it.
        let at = launch.argv.iter().position(|a| a == "--extension").unwrap();
        launch.argv.splice(at..at, ["--extension".into(), proxy.extension().to_string_lossy().into_owned()]);
        launch.argv.insert(1, "--disable-sigusr1".into());
        let mut add = |k: &str, v: &str| launch.env.push((k.into(), v.into()));
        add("MUYA_MODEL_RUN", "1");
        if socket {
            add("MUYA_MODEL_SOCKET", &proxy.proxy.socket().to_string_lossy());
        }
        if no_proxy {
            add("no_proxy", "muya.invalid");
            add("NO_PROXY", "muya.invalid");
        }
        if let Some(p) = https_proxy {
            add("HTTPS_PROXY", p);
        }
    }
    let mut rpc = Rpc::start(&launch.argv, &project, &launch.env);
    rpc.ready();
    rpc
}

fn bound(mut rpc: Rpc, grant: Option<&Grant>) -> Rpc {
    if let Some(g) = grant {
        g.bind(rpc.pid()).unwrap();
    }
    rpc.send(json!({"id": "s", "type": "get_state"}));
    let (_, v) = rpc.wait("get_state", TURN, |v| v["command"] == "get_state").unwrap();
    assert_eq!(v["data"]["model"]["id"], MODEL, "{v}");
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
        let grant = proxy.map(|p| p.grant(provider_of(format.0), format, provider.port));
        let way = match proxy {
            Some(proxy) => Way::Muya { proxy, socket: true, no_proxy: true, https_proxy: None },
            None => Way::Loopback { port: provider.port },
        };
        (bound(pi(dir, format, way), grant.as_ref()), grant)
    };

    let provider = Provider::start(dir.path(), &tag, None);
    let (mut rpc, _grant) = start(&provider);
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
    let (mut rpc, _grant) = start(&silent);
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
        let grant = proxy.grant(provider_of(format.0), format, provider.port);
        let (url, seen) = recorder();
        let way = Way::Muya { proxy: &proxy, socket: false, no_proxy: true, https_proxy: Some(&url) };
        let mut rpc = bound(pi(&dir, format, way), Some(&grant));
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
    let way = Way::Muya { proxy: &proxy, socket: false, no_proxy: false, https_proxy: Some(&url) };
    let mut rpc = bound(pi(&dir, FORMATS[0], way), None);
    rpc.say("hello");
    wait_until("Pi to come to the HTTP proxy", TURN, || !seen.lock().unwrap().is_empty());
    println!("without the exception list the proxy received: {}", seen.lock().unwrap()[0]);
    assert!(seen.lock().unwrap()[0].contains("muya.invalid"));
}
