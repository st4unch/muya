//! The model proxy with the stand-in Pi (docs/prd-agent-model-providers.md §11.1). Needs Node.js, no Pi and no network.

#[path = "common/model_rig.rs"]
mod rig;

use muya_core::background::model_proxy::{Api, Grant};
use muya_core::background::pi_setup::node_in;
use rig::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

const PROVIDER: &str = "muya-example-000000000001";
const SOON: Duration = Duration::from_secs(20);

struct StandIn {
    pi: Rpc,
    folder: PathBuf,
}

/// A stand-in in a throwaway Pi folder, not yet bound to a grant.
fn stand_in(dir: &tempfile::TempDir, proxy: &Proxy, format: (Api, &str, &str)) -> StandIn {
    let node = node_in(std::env::split_paths(&std::env::var_os("PATH").unwrap())).expect("Node.js 22.19 or newer on the PATH");
    let root = dir.path().join(format!("pi-{}", format.1));
    let folder = root.join("app/node_modules/@earendil-works/pi-coding-agent/dist/bundle");
    let (agent, work) = (root.join("agent"), root.join("work"));
    for d in [&folder, &agent, &work] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(folder.join("cli.js"), include_str!("fixtures/pi_standin.mjs")).unwrap();
    std::fs::write(folder.join("package.json"), r#"{"type":"module"}"#).unwrap();
    let models = json!({"providers": {PROVIDER: {"baseUrl": format!("https://muya.invalid/m/{PROVIDER}"), "api": format.1, "apiKey": "$MUYA_MODEL_RUN", "models": [{"id": MODEL}]}}});
    std::fs::write(agent.join("models.json"), models.to_string()).unwrap();
    let argv = [
        node,
        folder.join("cli.js").to_string_lossy().into_owned(),
        "--extension".into(),
        proxy.extension().to_string_lossy().into_owned(),
        "--model".into(),
        format!("{PROVIDER}/{MODEL}"),
    ];
    let env = [
        ("PATH", "/usr/bin:/bin".to_string()),
        ("HOME", root.to_string_lossy().into_owned()),
        ("PI_CODING_AGENT_DIR", agent.to_string_lossy().into_owned()),
        ("MUYA_MODEL_SOCKET", proxy.proxy.socket().to_string_lossy().into_owned()),
        ("MUYA_MODEL_RUN", "1".to_string()),
    ]
    .map(|(k, v)| (k.to_string(), v));
    let mut pi = Rpc::start(&argv, &work, &env);
    pi.ready();
    StandIn { pi, folder }
}

impl StandIn {
    fn bound(mut self, grant: &Grant) -> Self {
        grant.bind(self.pi.pid()).unwrap();
        self.pi.send(json!({"id": "s", "type": "get_state"}));
        let (_, v) = self.pi.wait("get_state", SOON, |v| v["command"] == "get_state").unwrap();
        assert_eq!(v["data"]["model"]["provider"], PROVIDER);
        self
    }

    fn ask(&mut self, task: &str) -> String {
        self.pi.say(task);
        text(&self.pi.turn(SOON).unwrap().1)
    }
}

/// A chat request as `RAW` and `CHILD` take it.
fn request(path: &str) -> Value {
    json!({"path": path, "headers": {"content-type": "application/json"}, "body": {"model": MODEL, "messages": [{"role": "user", "content": "hi"}]}})
}

#[test]
fn a_turn_with_a_tool_call_goes_through_the_socket_in_all_three_formats() {
    let dir = short_dir();
    let (proxy, provider) = (Proxy::new(dir.path()), Provider::start(dir.path(), "model", None));
    for format in FORMATS {
        let grant = proxy.grant(PROVIDER, format, provider.port);
        let mut pi = stand_in(&dir, &proxy, format).bound(&grant);
        assert_eq!(pi.ask(r#"TOOL bash {"command":"echo from-tool"}"#), "tool said: from-tool\n", "{}", format.1);
    }
    let paths: Vec<String> = provider.of("request").iter().map(|r| r["path"].as_str().unwrap().to_string()).collect();
    assert_eq!(paths, ["/v1/chat/completions", "/v1/chat/completions", "/v1/responses", "/v1/responses", "/v1/messages", "/v1/messages"]);
    // The provider's key arrives instead of Pi's placeholder, which stays on the Mac.
    let keyed = |r: &Value| r["headers"]["authorization"] == format!("Bearer {KEY}") && r["headers"]["x-api-key"].is_null();
    assert!(provider.of("request").iter().all(keyed), "{:?}", provider.of("request"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(proxy.proxy.socket()).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn only_the_granted_process_gets_an_answer() {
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
fn stopping_an_unread_stream_closes_the_connection_to_the_provider() {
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
