//! The model proxy with the stand-in Pi (docs/prd-agent-model-providers.md §11.1). Needs Node.js, no Pi and no network.

#[path = "common/model_rig.rs"]
mod rig;

use muya_core::background::model_proxy::{header_allowed, Auth, Grant, End, Limits, Network, Seams, ShellProxy, Status, Target};
use rig::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn a_turn_with_a_tool_call_goes_through_the_socket_in_all_three_formats() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    for format in FORMATS {
        let mut keyless = target(PROVIDER, format, format!("http://127.0.0.1:{}{}", provider.port, format.2));
        (keyless.auth, keyless.key) = (Auth::None, None);
        let grant = proxy.of(keyless);
        let mut pi = stand_in(&dir, &proxy, format).bound(&grant);
        assert_eq!(pi.ask(r#"TOOL bash {"command":"echo from-tool"}"#), "tool said: from-tool\n", "{}", format.1);
    }
    let paths: Vec<String> = provider.of("request").iter().map(|r| r["path"].as_str().unwrap().to_string()).collect();
    assert_eq!(paths, ["/v1/chat/completions", "/v1/chat/completions", "/v1/responses", "/v1/responses", "/v1/messages", "/v1/messages"]);
    // Pi's placeholder key stays on the Mac.
    assert!(provider.of("request").iter().all(|r| r["headers"]["authorization"].is_null() && r["headers"]["x-api-key"].is_null()));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(proxy.proxy.socket()).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn ac5_only_the_granted_process_gets_an_answer() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    let grant = proxy.grant(PROVIDER, FORMATS[0], provider.port);
    let mut pi = stand_in(&dir, &proxy, FORMATS[0]).bound(&grant);
    let full = format!("/m/{PROVIDER}/chat/completions");

    let own = pi.ask(&format!("RAW {}", request("/chat/completions")));
    assert!(own.starts_with("status=200 "), "{own}");
    let asked = provider.of("request").len();
    assert_eq!(asked, 1);

    // Its child, as its shell would be.
    assert_eq!(pi.ask(&format!("CHILD {}", request(&full))), "closed");
    // An unrelated process: this one.
    let mut other = std::os::unix::net::UnixStream::connect(proxy.proxy.socket()).unwrap();
    other.set_read_timeout(Some(SOON)).unwrap();
    let _ = other.write_all(format!("POST {full} HTTP/1.1\r\nhost: muya.invalid\r\ncontent-length: 0\r\n\r\n").as_bytes());
    let mut answer = Vec::new();
    let _ = other.read_to_end(&mut answer);
    assert!(answer.is_empty(), "{}", String::from_utf8_lossy(&answer));
    // The granted process with the path of another provider.
    let mut wrong = request("/m/muya-other-000000000002/chat/completions");
    wrong["direct"] = json!(true);
    let said = pi.ask(&format!("RAW {wrong}"));
    assert!(said.starts_with("status=404 ") && said.contains("Muya does not pass on this kind of request."), "{said}");
    assert_eq!(provider.of("request").len(), asked, "the provider saw a refused request");

    drop(grant);
    // §7.3: the process that had the grant gets the sentence and nothing else.
    let said = pi.ask(&format!("RAW {}", request("/chat/completions")));
    assert!(said.starts_with("status=401 ") && said.contains("This run has ended."), "{said}");
    assert_eq!(provider.of("request").len(), asked);
}

#[test]
fn ac11_stopping_an_unread_stream_closes_the_connection_to_the_provider() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let step = json!([{"path": "/v1/chat/completions", "events": [format!("{{\"pad\":\"{}\"}}", "x".repeat(4096))], "repeat": 100000, "then": "hang"}]);
    let provider = Provider::start(dir.path(), "model", Some(step));
    let grant = proxy.grant(PROVIDER, FORMATS[0], provider.port);
    let mut pi = stand_in(&dir, &proxy, FORMATS[0]).bound(&grant);
    pi.pi.say("READ 4096");
    // Unread, the stream stops well before its 400 MB.
    let total = || provider.of("bytes").last().map_or(0, |l| l["total"].as_u64().unwrap());
    let mut before = 0;
    wait_until("the stream to stand still", SOON, || {
        std::thread::sleep(Duration::from_millis(400));
        let now = total();
        std::mem::replace(&mut before, now) == now && now > 0
    });
    println!("{before} bytes had left the provider when the unread stream stood still");
    assert!(before < 16 << 20, "{before} bytes left the provider although Pi stopped reading");
    assert!(provider.of("close").is_empty());
    let at = now_ms();
    pi.pi.send(json!({"type": "abort"}));
    wait_until("the close", SOON, || !provider.of("close").is_empty());
    let close = &provider.of("close")[0];
    assert!(close["by"] == "peer" && close["t"].as_u64().unwrap() - at <= 1000, "{close} after {at}");
    assert_eq!(text(&pi.pi.turn(SOON).unwrap().1), "paused");
    assert_eq!(pi.ask("ENV MUYA_MODEL_RUN"), "set");
    assert_eq!(pi.ask("ENV MUYA_NOT_SET"), "not set");
    assert!(std::fs::read_to_string(pi.folder.join("standin.log")).unwrap().contains(r#""word":"READ","kind":"first-byte","status":200"#));
}

#[test]
fn a_scripted_step_answers_once_and_the_proxy_keeps_back_what_it_should() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let step = |extra: Value| {
        let mut s = json!({"path": "/v1/chat/completions", "model": MODEL});
        s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s
    };
    let script = json!([
        step(json!({"model": "another-model", "body": "not for this request"})),
        step(json!({"status": 429, "headers": {"retry-after": "7", "set-cookie": "a=b"}, "body": "slow down"})),
        step(json!({"status": 302, "headers": {"location": "http://127.0.0.1:9/"}, "body": ""})),
        step(json!({"events": ["one", "two"], "repeat": 2, "delayMs": 20, "then": "close"})),
    ]);
    let provider = Provider::start(dir.path(), "model", Some(script));
    let grant = proxy.grant(PROVIDER, FORMATS[0], provider.port);
    let mut pi = stand_in(&dir, &proxy, FORMATS[0]).bound(&grant);
    let ask = format!("RAW {}", request("/chat/completions"));

    assert_eq!(pi.ask(&ask), "status=429 slow down");
    let said = pi.ask(&ask);
    assert!(said.starts_with("status=502 ") && said.contains("redirects to another address"), "{said}");
    // Cut off in the middle: no whole answer arrives.
    assert_eq!(pi.ask(&ask), "closed");
    assert_eq!((provider.of("event").len(), provider.of("close")[0]["by"].as_str()), (4, Some("self")));
    assert!(pi.ask(&ask).starts_with("status=599"), "every step is used once");

    let log = std::fs::read_to_string(pi.folder.join("standin.log")).unwrap();
    let first: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert!(first["headers"]["retry-after"] == "7" && first["headers"]["set-cookie"].is_null(), "{first}");
}

/// A stand-in that is the bound process of a grant for `target`.
fn run(dir: &tempfile::TempDir, proxy: &Proxy, target: Target) -> (Grant, StandIn) {
    let format = FORMATS.into_iter().find(|f| f.0 == target.api).unwrap();
    let grant = proxy.of(target);
    let pi = stand_in(dir, proxy, format).bound(&grant);
    (grant, pi)
}

/// The same with this test as the bound process, which then writes to the socket itself.
fn mine(proxy: &Proxy, target: Target) -> Grant {
    let grant = proxy.of(target);
    grant.bind(std::process::id() as i32).unwrap();
    grant
}

fn local(provider: &Provider) -> Target {
    target(PROVIDER, FORMATS[0], format!("http://127.0.0.1:{}/v1", provider.port))
}

fn chat() -> String {
    format!("/m/{PROVIDER}/chat/completions")
}

fn hello() -> Vec<u8> {
    json!({"model": MODEL, "messages": []}).to_string().into_bytes()
}

fn raw(spec: &Value) -> String {
    format!("RAW {spec}")
}

/// The `done` lines the stand-in wrote for its requests, in order.
fn done(pi: &StandIn) -> Vec<Value> {
    let log = std::fs::read_to_string(pi.folder.join("standin.log")).unwrap_or_default();
    log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|l| l["kind"] == "done").collect()
}

#[test]
fn ac12_one_process_cannot_take_the_connections_of_another() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let step = json!({"path": "/v1/chat/completions", "body": "{}"});
    let provider = Provider::start(dir.path(), "model", Some(json!([step, step, step])));
    let grant = mine(&proxy, local(&provider));
    let (_other, mut pi) = run(&dir, &proxy, local(&provider));
    let idle = || std::os::unix::net::UnixStream::connect(proxy.proxy.socket()).unwrap();
    let ask = || post(proxy.proxy.socket(), &chat(), &["content-type: application/json"], &hello());

    let mut held: Vec<_> = (0..6).map(|_| idle()).collect();
    assert!(ask().is_none(), "the seventh connection of one process");
    assert!(pi.ask(&raw(&request("/chat/completions"))).starts_with("status=200 "), "another run is still served");
    drop(held.pop());
    wait_until("the place to be free", SOON, || ask().is_some_and(|got| got.status == 200));

    // Once the grant has ended, two.
    drop(grant);
    drop(held);
    let ended = || ask().is_some_and(|got| got.status == 401);
    wait_until("the ended process to be told", SOON, ended);
    let mut two: Vec<_> = (0..2).map(|_| idle()).collect();
    assert!(ask().is_none(), "the third connection of an ended process");
    drop(two.pop());
    wait_until("the place to be free again", SOON, ended);
}

fn answered(events: &[&str]) -> Value {
    json!({"path": "/v1/chat/completions", "events": events})
}

#[test]
fn ac1_the_key_arrives_as_bearer_with_the_providers_headers_and_stored_query_and_nothing_else() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let step = |path: &str| json!({"path": path, "headers": {"set-cookie": "a=b", "location": "http://127.0.0.1:9/", "server": "x", "retry-after-ms": "5", "x-ratelimit-remaining": "9", "x-request-id": "r1"}, "body": "{}"});
    let provider = Provider::start(dir.path(), "model", Some(json!([step("/v1/chat/completions"), step("/v1/chat/completions"), step("/v1/chat/completions"), step("/v1/messages")])));
    let sent = ["authorization: Bearer from-pi", "x-api-key: from-pi", "cookie: c=1", "x-team: from-pi", "x-other: 1", "accept: text/event-stream", "user-agent: pi/1", "anthropic-beta: b", "idempotency-key: k", "x-client-request-id: q", "anthropic-version: 2023-06-01", "content-type: application/json"];
    let ask = |t: Target, path: &str| {
        let _grant = mine(&proxy, t);
        let got = post(proxy.proxy.socket(), path, &sent, &hello()).unwrap();
        (got, provider.of("request").last().unwrap().clone())
    };

    let mut t = local(&provider);
    t.base_url.push_str("/?api-version=2&a=1");
    t.headers = vec![("x-team".into(), "blue".to_string().into())];
    let (got, seen) = ask(t.clone(), &chat());
    assert_eq!(seen["path"], "/v1/chat/completions?api-version=2&a=1");
    let h = &seen["headers"];
    assert_eq!(h["authorization"], format!("Bearer {KEY}"));
    assert_eq!(h["x-team"], "blue");
    assert!(h["x-api-key"].is_null() && h["cookie"].is_null() && h["x-other"].is_null(), "{h}");
    assert_eq!((h["host"].as_str(), h["accept"].as_str()), (Some(format!("127.0.0.1:{}", provider.port).as_str()), Some("text/event-stream")));
    for name in ["user-agent", "anthropic-beta", "idempotency-key", "x-client-request-id", "anthropic-version", "content-type"] {
        assert!(!h[name].is_null(), "{name}");
    }
    assert_eq!(got.header("x-request-id"), Some("r1"));
    assert_eq!((got.header("retry-after-ms"), got.header("x-ratelimit-remaining")), (Some("5"), Some("9")));
    assert!(got.header("set-cookie").is_none() && got.header("location").is_none() && got.header("server").is_none(), "{got:?}");

    t.auth = Auth::XApiKey;
    let (_, seen) = ask(t.clone(), &chat());
    assert_eq!(seen["headers"]["x-api-key"], KEY);
    assert!(seen["headers"]["authorization"].is_null());

    (t.auth, t.key, t.headers) = (Auth::None, None, vec![]);
    let (_, seen) = ask(t, &chat());
    assert!(seen["headers"]["authorization"].is_null() && seen["headers"]["x-api-key"].is_null());

    // The one query that is accepted is not sent on.
    let messages = target(PROVIDER, FORMATS[2], format!("http://127.0.0.1:{}", provider.port));
    let (got, seen) = ask(messages, &format!("/m/{PROVIDER}/v1/messages?beta=true"));
    assert_eq!((got.status, seen["path"].as_str()), (200, Some("/v1/messages")));
}

#[test]
fn ac6_other_methods_paths_and_queries_are_refused() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    let base = format!("/m/{PROVIDER}");
    for (method, path) in [("GET", "/chat/completions"), ("POST", "/models"), ("POST", "/chat/completions/../models"), ("POST", "/chat/completions?x=1"), ("POST", "/chat/completions?beta=true"), ("POST", "/responses")] {
        let mut spec = request(&format!("{base}{path}"));
        (spec["method"], spec["direct"]) = (json!(method), json!(true));
        let said = pi.ask(&raw(&spec));
        assert!(said.starts_with("status=404 ") && said.contains("Muya does not pass on this kind of request."), "{method} {path}: {said}");
    }
    assert!(provider.of("open").is_empty(), "the provider saw a refused request");
}

#[test]
fn ac7_a_model_outside_the_list_gets_403() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    let bodies = [json!({"model": "exam"}).to_string(), json!({"model": [MODEL]}).to_string(), "not json".into(), format!(r#"{{"model":"other","model":"{MODEL}"}}"#)];
    for body in bodies {
        let mut spec = request("/chat/completions");
        spec["body"] = json!(body);
        let said = pi.ask(&raw(&spec));
        assert!(said.starts_with("status=403 ") && said.contains("This model is not in the list of Example proxy."), "{body}: {said}");
    }
    assert!(provider.of("open").is_empty());
}

#[test]
fn ac8_a_redirect_is_not_followed() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let second = Provider::start(dir.path(), "second", None);
    let to = format!("http://127.0.0.1:{}/v1/chat/completions", second.port);
    let provider = Provider::start(dir.path(), "model", Some(json!([{"path": "/v1/chat/completions", "status": 302, "headers": {"location": to}, "body": ""}])));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    let said = pi.ask(&raw(&request("/chat/completions")));
    assert!(said.starts_with("status=502 ") && said.contains("Example proxy redirects to another address. Enter the final address."), "{said}");
    assert!(second.of("open").is_empty());
}

#[test]
fn ac9_the_first_bytes_arrive_before_the_provider_has_sent_event_3() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let events: Vec<String> = (0..10).map(|n| format!("{{\"n\":{n}}}")).collect();
    let provider = Provider::start(dir.path(), "model", Some(json!([{"path": "/v1/chat/completions", "events": events, "delayMs": 200}])));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    assert_eq!(pi.ask("READ 1"), "paused");
    wait_until("event 3", SOON, || provider.of("event").len() >= 3);
    let log = std::fs::read_to_string(pi.folder.join("standin.log")).unwrap();
    let first: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(first["kind"], "first-byte");
    assert!(first["t"].as_u64().unwrap() < provider.of("event")[2]["t"].as_u64().unwrap(), "{first} {:?}", provider.of("event"));
}

#[test]
fn ac11_a_caller_that_goes_away_closes_the_provider_within_1_s() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let script = json!([
        {"path": "/v1/chat/completions", "events": ["one"], "then": "hang"},
        {"path": "/v1/chat/completions", "then": "hang"},
    ]);
    let provider = Provider::start(dir.path(), "model", Some(script));
    let _grant = mine(&proxy, local(&provider));
    // In the middle of a stream, then before the provider has answered at all.
    for n in 1..=2 {
        let mut from = send(proxy.proxy.socket(), "POST", &chat(), &[], &hello());
        wait_until("the request", SOON, || provider.of("request").len() == n);
        if n == 1 {
            let mut buf = [0u8; 64];
            assert!(from.read(&mut buf).unwrap() > 0);
        }
        assert_eq!(provider.of("close").len(), n - 1);
        let at = now_ms();
        drop(from);
        wait_until("the close", SOON, || provider.of("close").len() == n);
        let close = provider.of("close")[n - 1].clone();
        assert!(close["by"] == "peer" && close["t"].as_u64().unwrap().saturating_sub(at) <= 1000, "{close} after {at}");
    }
}

#[test]
fn ac12_a_body_of_32_mib_passes_and_one_byte_more_gets_413() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    let mut spec = request("/chat/completions");
    spec["bodyBytes"] = json!(33_554_433);
    let said = pi.ask(&raw(&spec));
    assert!(said.starts_with("status=413 ") && said.contains("The request is larger than 32 MB."), "{said}");
    assert!(provider.of("open").is_empty());
    assert_eq!(proxy.proxy.bodies_peak(), 0, "a body that is too large was kept");
    spec["bodyBytes"] = json!(33_554_432);
    let said = pi.ask(&raw(&spec));
    assert!(said.starts_with("status=200 "), "{}", &said[..said.len().min(200)]);
    assert_eq!(provider.of("request")[0]["body"].as_str().unwrap().len(), 33_554_432);
}

#[test]
fn ac12_the_fifth_request_of_a_run_gets_429_and_a_silent_provider_504() {
    let dir = short_dir();
    let limits = Limits { first_byte: Duration::from_secs(1), idle: Duration::from_secs(1), ..Limits::default() };
    let proxy = Proxy::with(dir.path(), Seams { limits, ..Seams::default() });
    let silent = json!({"path": "/v1/chat/completions", "then": "hang"});
    let provider = Provider::start(dir.path(), "model", Some(json!(vec![silent; 5])));
    let (_grant, mut pi) = run(&dir, &proxy, local(&provider));
    let mut spec = request("/chat/completions");
    spec["times"] = json!(5);
    pi.ask(&raw(&spec));
    let lines = done(&pi);
    let busy: Vec<&Value> = lines.iter().filter(|l| l["status"] == 429).collect();
    assert_eq!((lines.len(), busy.len(), lines.iter().filter(|l| l["status"] == 504).count()), (5, 1, 4), "{lines:?}");
    assert_eq!(busy[0]["headers"]["retry-after"], "1");
    // The places are free again.
    let said = pi.ask(&raw(&request("/chat/completions")));
    assert!(said.starts_with("status=504 ") && said.contains("Example proxy did not answer in time."), "{said}");
}

#[test]
fn ac12_requests_of_all_runs_their_bodies_and_the_connections_are_limited() {
    let dir = short_dir();
    let limits = Limits { total: 2, max_bodies: 100_000, ..Limits::default() };
    let proxy = Proxy::with(dir.path(), Seams { limits, ..Seams::default() });
    let silent = json!({"path": "/v1/chat/completions", "then": "hang"});
    let provider = Provider::start(dir.path(), "model", Some(json!(vec![silent; 2])));
    let _grant = mine(&proxy, local(&provider));
    let socket = proxy.proxy.socket();

    let too_much = json!({"model": MODEL, "pad": "x".repeat(100_000)}).to_string();
    let got = post(socket, &chat(), &[], too_much.as_bytes()).unwrap();
    assert_eq!((got.status, got.header("retry-after")), (429, Some("1")), "{}", got.text());
    let held: Vec<_> = (0..2).map(|_| send(socket, "POST", &chat(), &[], &hello())).collect();
    wait_until("two requests", SOON, || provider.of("request").len() == 2);
    assert_eq!(post(socket, &chat(), &[], &hello()).unwrap().status, 429);
    drop(held);

    // 32 connections that say nothing; the next one is closed at once.
    wait_until("the two places to be free", SOON, || provider.of("close").len() == 2);
    std::thread::sleep(Duration::from_millis(200));
    let idle: Vec<_> = (0..32).map(|_| std::os::unix::net::UnixStream::connect(socket).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(200));
    let started = std::time::Instant::now();
    assert!(post(socket, "/nothing", &[], b"").is_none());
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(idle);
    wait_until("a connection to be free", SOON, || post(socket, "/nothing", &[], b"").is_some_and(|g| g.status == 404));
}

#[test]
fn times_and_the_answer_size_end_a_request() {
    let dir = short_dir();
    let ms = Duration::from_millis;
    let silent_after = json!({"path": "/v1/chat/completions", "events": ["one"], "then": "hang"});
    let long = json!({"path": "/v1/chat/completions", "events": ["tick"], "repeat": 1000, "delayMs": 20});
    let big = json!({"path": "/v1/chat/completions", "events": ["x".repeat(4000)], "repeat": 100});
    let provider = Provider::start(dir.path(), "model", Some(json!([silent_after, long, big])));
    let with = |limits: Limits| {
        let proxy = Proxy::with(&dir.path().join("."), Seams { limits, ..Seams::default() });
        let grant = mine(&proxy, local(&provider));
        (proxy, grant)
    };
    let timed = |proxy: &Proxy| {
        let started = std::time::Instant::now();
        let got = post(proxy.proxy.socket(), &chat(), &[], &hello());
        (got, started.elapsed())
    };

    let (proxy, _grant) = with(Limits { idle: ms(500), ..Limits::default() });
    let (got, took) = timed(&proxy);
    let got = got.unwrap();
    assert!(!got.whole && got.text().contains("one") && took > ms(400) && took < ms(3000), "{got:?} {took:?}");
    drop(proxy);

    let (proxy, _grant) = with(Limits { request: ms(700), ..Limits::default() });
    let (got, took) = timed(&proxy);
    assert!(!got.unwrap().whole && took > ms(600) && took < ms(3000), "{took:?}");
    drop(proxy);

    let (proxy, _grant) = with(Limits { max_answer: 10_000, ..Limits::default() });
    let got = timed(&proxy).0.unwrap();
    assert!(!got.whole && got.body.len() <= 10_000, "{}", got.body.len());
    drop(proxy);

    // Headers that never end, and a body that never comes: closed without an answer.
    let (proxy, _grant) = with(Limits { header: ms(500), body: ms(500), ..Limits::default() });
    for head in ["POST /x HTTP/1.1\r\nhost: a\r\n".to_string(), format!("POST {} HTTP/1.1\r\nhost: a\r\ncontent-length: 5\r\n\r\n", chat())] {
        let mut to = std::os::unix::net::UnixStream::connect(proxy.proxy.socket()).unwrap();
        to.set_read_timeout(Some(SOON)).unwrap();
        to.write_all(head.as_bytes()).unwrap();
        let started = std::time::Instant::now();
        let mut answer = Vec::new();
        let _ = to.read_to_end(&mut answer);
        assert!(started.elapsed() > ms(300) && started.elapsed() < ms(3000) && parse(&answer).is_none_or(|g| g.status == 408), "{}", String::from_utf8_lossy(&answer));
    }
    assert_eq!(provider.of("request").len(), 3);
}

#[test]
fn ac14_auto_follows_the_shells_http_proxy_and_direct_does_not() {
    let dir = short_dir();
    let name = "models.example.test";
    let certs = certs(dir.path(), &[name]);
    let provider = Provider::tls(dir.path(), "model", None, &certs);
    let dns = dns_file(dir.path(), json!({name: ["127.0.0.1"]}));
    let proxy = Proxy::with(dir.path(), Seams { dns: Some(dns.clone()), ca: Some(certs.ca.clone()), ..Seams::default() });
    let (tunnel, seen) = connect_proxy(provider.port);
    let through = |network: Network, env: &[(&str, &str)]| {
        let mut t = target(PROVIDER, FORMATS[0], format!("https://{name}:{}/v1", provider.port));
        t.network = network;
        t.shell_proxy = ShellProxy::from_env(&env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        let (_grant, mut pi) = run(&dir, &proxy, t);
        pi.ask(&raw(&request("/chat/completions")))
    };
    let lookups = || std::fs::read_to_string(format!("{}.log", dns.display())).unwrap_or_default().lines().count();

    let said = through(Network::Auto, &[("HTTPS_PROXY", &tunnel)]);
    assert!(said.starts_with("status=200 "), "{said}");
    assert_eq!(*seen.lock().unwrap(), [format!("CONNECT {name}:{} HTTP/1.1", provider.port)]);
    assert_eq!(lookups(), 0, "the HTTP proxy resolves the name");

    for (network, env) in [(Network::Direct, vec![("HTTPS_PROXY", tunnel.as_str())]), (Network::Auto, vec![("HTTPS_PROXY", tunnel.as_str()), ("NO_PROXY", "other.test,.example.test")])] {
        let said = through(network, &env);
        assert!(said.starts_with("status=200 "), "{said}");
    }
    assert_eq!((seen.lock().unwrap().len(), lookups(), provider.of("request").len()), (1, 2, 3));

    let said = through(Network::Auto, &[("ALL_PROXY", "socks5://127.0.0.1:1")]);
    assert!(said.starts_with("status=502 ") && said.contains("Your shell sets a SOCKS proxy, which Muya cannot use. Set the network to direct."), "{said}");
    assert!(through(Network::Direct, &[("ALL_PROXY", "socks5://127.0.0.1:1")]).starts_with("status=200 "));
    assert_eq!(provider.of("request").len(), 4);
}

#[test]
fn ac14_no_proxy_entries_and_an_address_behind_an_http_proxy() {
    let dir = short_dir();
    // No name resolves here: only the way counts, and nothing is asked of the system's name service.
    let dns = dns_file(dir.path(), json!({}));
    let proxy = Proxy::with(dir.path(), Seams { dns: Some(dns.clone()), ..Seams::default() });
    let lookups = || std::fs::read_to_string(format!("{}.log", dns.display())).unwrap_or_default().lines().count();
    let (tunnel, seen) = connect_proxy(9);
    let asked = |url: &str, no_proxy: &str| {
        let mut t = target(PROVIDER, FORMATS[0], url.into());
        t.shell_proxy = ShellProxy { https: Some(tunnel.clone()), all: None, no_proxy: Some(no_proxy.into()) };
        let _grant = mine(&proxy, t);
        let before = seen.lock().unwrap().len();
        let got = post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap();
        assert_eq!(got.status, 502, "{url} {no_proxy}");
        seen.lock().unwrap().len() > before
    };
    // Nothing answers on any of these: only the way counts.
    assert!(asked("https://a.example.test:9/v1", ""));
    assert!(asked("https://a.example.test:9/v1", "ample.test, other.test, a.example.test:10, 10.0.0.0/8"));
    for list in ["*", "example.test", "*.example.test", ".example.test", "a.example.test:9"] {
        let before = lookups();
        assert!(!asked("https://a.example.test:9/v1", list), "{list}");
        assert_eq!(lookups(), before + 1, "{list}: the direct way looks the name up itself");
    }
    // A literal that is never allowed is refused although a proxy would take it.
    assert!(!asked("https://169.254.169.254/v1", ""));
    assert!(!asked("https://0.0.0.0:9/v1", ""));
    // Loopback stays on this Mac, and a key without encryption never goes to a proxy.
    assert!(!asked("https://127.0.0.1:9/v1", ""));
    assert!(!asked("http://127.0.0.1:9/v1", ""));
}

#[test]
fn ac15_an_untrusted_certificate_gives_tls_and_a_trusted_one_an_answer_over_https() {
    let dir = short_dir();
    let certs = certs(dir.path(), &["127.0.0.1"]);
    let provider = Provider::tls(dir.path(), "model", None, &certs);
    let ask = |ca: Option<PathBuf>| {
        let proxy = Proxy::with(dir.path(), Seams { ca, ..Seams::default() });
        let (_grant, mut pi) = run(&dir, &proxy, target(PROVIDER, FORMATS[0], format!("https://127.0.0.1:{}/v1", provider.port)));
        pi.ask(&raw(&request("/chat/completions")))
    };
    let said = ask(None);
    assert!(said.starts_with("status=502 ") && said.contains("The certificate of Example proxy is not trusted on this Mac."), "{said}");
    assert!(provider.of("request").is_empty());
    let said = ask(Some(certs.ca.clone()));
    assert!(said.starts_with("status=200 data: "), "{said}");
    assert_eq!(provider.of("request")[0]["headers"]["authorization"], format!("Bearer {KEY}"));
}

#[test]
fn address_check_refuses_a_denied_address_at_every_connect() {
    let dir = short_dir();
    let name = "sneaky.example.test";
    let certs = certs(dir.path(), &[name, "0.0.0.0"]);
    let provider = Provider::tls(dir.path(), "model", None, &certs);
    // The fake provider comes first, so that without the check it would be reached.
    let dns = dns_file(dir.path(), json!({name: ["127.0.0.1", "0.0.0.0"]}));
    let proxy = Proxy::with(dir.path(), Seams { dns: Some(dns.clone()), ca: Some(certs.ca.clone()), ..Seams::default() });
    for host in [name, "0.0.0.0", "169.254.169.254", "unknown.example.test"] {
        let _grant = mine(&proxy, target(PROVIDER, FORMATS[0], format!("https://{host}:{}/v1", provider.port)));
        let got = post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap();
        assert!(got.status == 502 && got.text().contains("Can't reach Example proxy. Check the address and VPN."), "{host}: {}", got.text());
    }
    assert!(provider.of("open").is_empty(), "{:?}", provider.log());
    // The name answers differently at the next connect: the same grant then goes through.
    let _grant = mine(&proxy, target(PROVIDER, FORMATS[0], format!("https://{name}:{}/v1", provider.port)));
    dns_file(dir.path(), json!({name: ["127.0.0.1"]}));
    assert_eq!(post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap().status, 200);
    dns_file(dir.path(), json!({name: ["127.0.0.1", "0.0.0.0"]}));
    assert_eq!(post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap().status, 502);
    assert_eq!(provider.of("request").len(), 1);
}

#[test]
fn ac55_plain_http_is_checked_again_at_every_connect() {
    let dir = short_dir();
    let name = "models.internal.example.test";
    let provider = Provider::start(dir.path(), "model", None);
    // What `save` would see (§7.3), and what the next connect finds.
    let dns = dns_file(dir.path(), json!({name: ["10.0.0.5"]}));
    let proxy = Proxy::with(dir.path(), Seams { dns: Some(dns), ..Seams::default() });
    let mut t = target(PROVIDER, FORMATS[0], format!("http://{name}:{}/v1", provider.port));
    t.plain_http = true;
    let (grant, mut pi) = run(&dir, &proxy, t.clone());
    // Loopback first where there is one: with the rule broken, the request then stays on this Mac.
    for addresses in [vec!["127.0.0.1", "203.0.113.5"], vec!["127.0.0.1", "169.254.169.254"], vec!["203.0.113.5"]] {
        dns_file(dir.path(), json!({name: addresses}));
        let said = pi.ask(&raw(&request("/chat/completions")));
        assert!(said.starts_with("status=502 ") && said.contains("Example proxy is no longer inside your network. The key was not sent."), "{addresses:?}: {said}");
    }
    assert!(provider.of("open").is_empty(), "a connection was opened");
    dns_file(dir.path(), json!({name: ["127.0.0.1"]}));
    assert!(pi.ask(&raw(&request("/chat/completions"))).starts_with("status=200 "));
    drop(grant);

    // Without the operator's tick only this Mac is free: an internal address is refused too.
    t.plain_http = false;
    let _grant = mine(&proxy, t);
    dns_file(dir.path(), json!({name: ["127.0.0.1", "10.0.0.5"]}));
    let got = post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap();
    assert!(got.status == 502 && got.text().contains("no longer inside your network"), "{}", got.text());
    dns_file(dir.path(), json!({name: ["127.0.0.1"]}));
    assert_eq!(post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap().status, 200);
    assert_eq!(provider.of("request").len(), 2);
}

#[test]
fn ac56_header_names_and_values_a_provider_may_have() {
    for name in ["authorization", "x-api-key", "host", "cookie", "connection", "transfer-encoding", "proxy-authorization", "x-forwarded-for", "X-Forwarded-Host", "forwarded", "content-type", "content-length", "not a name", ""] {
        assert!(!header_allowed(name, "v"), "{name}");
    }
    for value in ["a\rb", "a\nb", "a\0b", &"x".repeat(8193)] {
        assert!(!header_allowed("x-team", value), "{value:?}");
    }
    assert!(header_allowed("X-Team", &"x".repeat(8192)) && header_allowed("api-version", "2024-01-01"));
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    for (name, value) in [("authorization", "Bearer x"), ("cookie", "a"), ("x-team", "a\r\nb")] {
        let mut t = target(PROVIDER, FORMATS[0], "http://127.0.0.1:9/v1".into());
        t.headers = vec![(name.into(), value.to_string().into())];
        assert!(proxy.proxy.grant(t, "run-1").is_err(), "{name}");
    }
    let mut keyless = target(PROVIDER, FORMATS[0], "http://127.0.0.1:9/v1".into());
    keyless.key = None;
    assert!(proxy.proxy.grant(keyless, "run-1").is_err());
    assert_eq!(proxy.proxy.status().grants, 0);
}

#[test]
fn an_ended_grant_tells_its_process_why_and_the_counts_follow() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let hang = json!({"path": "/v1/chat/completions", "events": ["one"], "then": "hang"});
    let provider = Provider::start(dir.path(), "model", Some(json!([hang])));
    let socket = proxy.proxy.socket().to_path_buf();
    let ask = || post(&socket, &chat(), &[], &hello()).unwrap();
    assert_eq!(proxy.proxy.status(), Status { grants: 0, held_keys: 0 });

    let grant = mine(&proxy, local(&provider));
    assert_eq!(proxy.proxy.status(), Status { grants: 1, held_keys: 1 });
    let mut from = send(&socket, "POST", &chat(), &[], &hello());
    let mut buf = [0u8; 64];
    assert!(from.read(&mut buf).unwrap() > 0);
    let at = now_ms();
    // The operator's lock cuts what is in flight.
    proxy.proxy.end(End::Locked, |t| t.key.is_some());
    wait_until("the close", SOON, || !provider.of("close").is_empty());
    assert!(provider.of("close")[0]["t"].as_u64().unwrap().saturating_sub(at) <= 1000);
    assert_eq!(proxy.proxy.status(), Status { grants: 0, held_keys: 0 });
    let got = ask();
    assert_eq!(got.status, 401);
    let body: Value = serde_json::from_slice(&got.body).unwrap();
    assert_eq!(body, json!({"error": {"message": "The Password Store was locked, so this agent has no access to Example proxy.", "type": "run_ended", "code": "run_ended"}}));
    // Also for what would otherwise be 404: the sentence and nothing else.
    assert_eq!(post(&socket, "/m/x/models", &[], b"").unwrap().status, 401);
    drop(grant);
    assert!(ask().text().contains("was locked"), "the first reason counts");

    let grant = mine(&proxy, target(PROVIDER, FORMATS[2], "http://127.0.0.1:9".into()));
    grant.end(End::SwitchedOff);
    assert!(ask().text().contains("Example proxy was switched off."));
    drop(mine(&proxy, target(PROVIDER, FORMATS[2], "http://127.0.0.1:9".into())));
    let body: Value = serde_json::from_slice(&ask().body).unwrap();
    assert_eq!(body, json!({"type": "error", "error": {"type": "run_ended", "message": "This run has ended."}}));
    let mut keyless = local(&provider);
    (keyless.auth, keyless.key) = (Auth::None, None);
    let _grant = mine(&proxy, keyless);
    assert_eq!(proxy.proxy.status(), Status { grants: 1, held_keys: 0 });
}

#[test]
fn key_and_header_values_are_removed_from_the_providers_error_bodies() {
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let quoted = "blue\"team/x";
    let echo = format!("bad key {KEY} and Bearer {KEY}, header {quoted}, in JSON {}", json!({"v": quoted}));
    // The key lies across the 64 KiB limit, once whole and once cut by the provider.
    let long = format!("{}{KEY}{}", "a".repeat(65_530), "b".repeat(5000));
    let half = format!("{}{}", "c".repeat(100), &KEY[..10]);
    let step = |status: u16, body: &str, then: &str| json!({"path": "/v1/chat/completions", "status": status, "headers": {"x-request-id": format!("id-{KEY}"), "retry-after": "7"}, "body": body, "then": then});
    let encoded = json!({"path": "/v1/chat/completions", "status": 500, "headers": {"content-encoding": "gzip"}, "body": KEY});
    let provider = Provider::start(dir.path(), "model", Some(json!([step(401, &echo, "end"), step(429, &long, "end"), step(503, &half, "close"), encoded])));
    let mut t = local(&provider);
    t.headers = vec![("x-team".into(), quoted.to_string().into())];
    let _grant = mine(&proxy, t);
    let ask = || post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap();

    let got = ask();
    assert_eq!(got.status, 401);
    assert_eq!(got.text(), r#"bad key [removed] and Bearer [removed], header [removed], in JSON {"v":"[removed]"}"#);
    assert_eq!((got.header("retry-after"), got.header("x-request-id")), (Some("7"), None));
    let got = ask();
    assert!(got.status == 429 && got.body.len() <= 65_536 && !got.text().contains("SENTI"), "{} {}", got.status, got.body.len());
    assert!(got.text().contains("[remov"));
    let got = ask();
    assert_eq!((got.status, got.text()), (503, "c".repeat(100)));
    let got = ask();
    assert_eq!((got.status, got.body.len()), (500, 0));
}

#[test]
fn one_debug_line_per_request_with_only_its_numbers() {
    let dir = short_dir();
    let at = dir.path().join("debug.log");
    muya_core::debuglog::set(true, at.to_str().unwrap());
    let proxy = Proxy::new(dir.path());
    let provider = Provider::start(dir.path(), "model", Some(json!([answered(&["secret-answer"])])));
    let grant = proxy.proxy.grant(local(&provider), "run-log-7").unwrap();
    grant.bind(std::process::id() as i32).unwrap();
    post(proxy.proxy.socket(), &chat(), &[], &hello()).unwrap();
    post(proxy.proxy.socket(), &chat(), &[], br#"{"model":"secret-model"}"#).unwrap();
    let mine = || std::fs::read_to_string(&at).unwrap_or_default().lines().filter(|l| l.contains("run=run-log-7 ")).map(str::to_string).collect::<Vec<_>>();
    wait_until("two lines", SOON, || mine().len() == 2);
    let lines: Vec<String> = mine().iter().map(|l| l.split_once("[model] ").unwrap().1.split(" ms=").next().unwrap().to_string()).collect();
    let bytes = "data: secret-answer\n\n".len();
    assert_eq!(lines[0], format!("run=run-log-7 provider={PROVIDER} status=2xx code=- bytes={bytes}"));
    assert!(lines[1].starts_with(&format!("run=run-log-7 provider={PROVIDER} status=4xx code=model_not_allowed bytes=")), "{}", lines[1]);
    let all = mine().join("\n");
    assert!(!all.contains(KEY) && !all.contains("127.0.0.1") && !all.contains("secret-"), "{all}");
}

#[test]
fn test_limits_are_read_from_their_text() {
    let mut l = Limits::default();
    l.set("first_byte_ms=1000,idle_ms=7,state_ms=500,max_answer=9,junk");
    assert_eq!((l.first_byte, l.idle, l.max_answer, l.header), (Duration::from_secs(1), Duration::from_millis(7), 9, Duration::from_secs(10)));
}

#[test]
fn the_socket_replaces_only_a_left_over_file_and_must_fit_an_address() {
    let dir = short_dir();
    let at = dir.path().join("model.sock");
    std::fs::write(&at, "left over").unwrap();
    let proxy = Proxy::new(dir.path());
    let t = || target(PROVIDER, FORMATS[0], "http://127.0.0.1:9/v1".into());
    assert!(!at.metadata().is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_socket(&m.file_type())), "opened before the first grant");
    let _grant = proxy.of(t());
    assert!(std::os::unix::fs::FileTypeExt::is_socket(&at.metadata().unwrap().file_type()));
    // A socket that someone listens on is left alone.
    let second = Proxy::new(dir.path());
    assert!(second.proxy.grant(t(), "run-1").is_err());
    let long = dir.path().join("x".repeat(100));
    std::fs::create_dir(&long).unwrap();
    assert_eq!(Proxy::new(&long).proxy.grant(t(), "run-1").err().unwrap(), "Muya could not open its model connection.");
}

#[test]
fn ac14_the_lower_case_proxy_name_counts() {
    let env = [("HTTPS_PROXY", "http://upper"), ("https_proxy", "http://lower"), ("ALL_PROXY", "  "), ("NO_PROXY", "a.test")];
    let got = ShellProxy::from_env(&env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
    assert_eq!((got.https.as_deref(), got.all, got.no_proxy.as_deref()), (Some("http://lower"), None, Some("a.test")));
}

#[test]
fn request_headers_over_64_kib_are_refused() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    let _grant = mine(&proxy, local(&provider));
    let long = format!("x-pad: {}", "a".repeat(70 << 10));
    let got = post(proxy.proxy.socket(), &chat(), &[&long], &hello());
    assert!(got.as_ref().is_none_or(|g| g.status == 431), "{got:?}");
    assert!(provider.of("open").is_empty());
}
