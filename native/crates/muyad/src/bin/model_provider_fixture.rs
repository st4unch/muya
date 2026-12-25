//! A fake model provider for tests (docs/prd-agent-model-providers.md §11.1), loopback only. An entry of a step's `events` that starts with `event:` or `data:` is sent as it is; anything else as `data: <entry>`.

use std::{
    fs::File,
    io::Write,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_rustls::{rustls, TlsAcceptor};

const MAX_REQUEST: usize = 40 << 20;
/// Scripted answers: pieces of text, so that a stream has a start, a middle and an end.
const PIECE: usize = 16;
const MAX_PIECES: usize = 40;
const PIECE_DELAY_MS: u64 = 100;

struct Server {
    log: Mutex<File>,
    /// None = scripted mode. The flag marks a used step.
    script: Option<Mutex<Vec<(bool, Value)>>>,
}

impl Server {
    fn log(&self, conn: u64, kind: &str, more: Value) {
        let mut line = json!({"t": SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64), "conn": conn, "kind": kind});
        if let (Some(line), Value::Object(more)) = (line.as_object_mut(), more) {
            line.extend(more);
        }
        let mut file = self.log.lock().unwrap_or_else(|e| e.into_inner());
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

struct Ask {
    method: String,
    path: String,
    headers: serde_json::Map<String, Value>,
    body: Vec<u8>,
}

/// One connection. `Err` says who ended it.
struct Conn<S> {
    server: Arc<Server>,
    number: u64,
    from: ReadHalf<S>,
    to: WriteHalf<S>,
    seen: Vec<u8>,
    total: usize,
    logged: Instant,
}

#[derive(Debug, Clone, Copy)]
enum By {
    Peer,
    Fixture,
}

impl<S: AsyncRead + AsyncWrite> Conn<S> {
    async fn more(&mut self) -> Result<(), By> {
        let mut buf = [0u8; 16 * 1024];
        match self.from.read(&mut buf).await {
            Ok(n) if n > 0 && self.seen.len() + n <= MAX_REQUEST => {
                self.seen.extend_from_slice(&buf[..n]);
                Ok(())
            }
            Ok(n) if n > 0 => Err(By::Fixture),
            _ => Err(By::Peer),
        }
    }

    async fn request(&mut self) -> Result<Ask, By> {
        let end = loop {
            if let Some(at) = self.seen.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            self.more().await?;
        };
        let head = String::from_utf8_lossy(&self.seen[..end]).into_owned();
        let mut lines = head.lines();
        let mut first = lines.next().unwrap_or_default().split(' ').map(str::to_string);
        let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
        let mut headers = serde_json::Map::new();
        for (name, value) in lines.filter_map(|l| l.split_once(':')) {
            let (name, value) = (name.to_ascii_lowercase(), value.trim());
            let value = match headers.get(&name).and_then(Value::as_str) {
                Some(before) => format!("{before}, {value}"),
                None => value.to_string(),
            };
            headers.insert(name, value.into());
        }
        // The clients under test send the length; nothing here reads chunks.
        if headers.contains_key("transfer-encoding") {
            return Err(By::Fixture);
        }
        let length: usize = headers.get("content-length").and_then(Value::as_str).and_then(|v| v.parse().ok()).unwrap_or(0);
        if length > MAX_REQUEST {
            return Err(By::Fixture);
        }
        while self.seen.len() < end + length {
            self.more().await?;
        }
        let body = self.seen[end..end + length].to_vec();
        self.seen.drain(..end + length);
        Ok(Ask { method, path, headers, body })
    }

    fn report(&mut self) {
        self.logged = Instant::now();
        self.server.log(self.number, "bytes", json!({"total": self.total}));
    }

    async fn write(&mut self, mut bytes: &[u8]) -> Result<(), By> {
        while !bytes.is_empty() {
            match timeout(Duration::from_millis(100), self.to.write(bytes)).await {
                Ok(Ok(n)) if n > 0 => {
                    bytes = &bytes[n..];
                    self.total += n;
                }
                Ok(_) => return Err(By::Peer),
                // The other side does not read.
                Err(_) => self.report(),
            }
            if self.logged.elapsed() >= Duration::from_millis(100) {
                self.report();
            }
        }
        self.to.flush().await.map_err(|_| By::Peer)
    }

    /// Waits, and notices meanwhile that the other side went away.
    async fn pause(&mut self, time: Duration) -> Result<(), By> {
        let end = Instant::now() + time;
        while let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
            if let Ok(read) = timeout(left, self.more()).await {
                read?;
            }
        }
        Ok(())
    }

    async fn hang(&mut self) -> Result<(), By> {
        loop {
            self.more().await?;
        }
    }

    async fn answer(&mut self, step: &Value) -> Result<(), By> {
        let status = step["status"].as_u64().unwrap_or(200);
        let then = step["then"].as_str().unwrap_or("end");
        let delay = Duration::from_millis(step["delayMs"].as_u64().unwrap_or(0));
        let (events, body) = (step["events"].as_array(), step["body"].as_str());
        // Nothing to say and not to end: the answer never starts.
        if events.is_none() && body.is_none() && then != "end" {
            return if then == "hang" { self.hang().await } else { Err(By::Fixture) };
        }
        let mut head = format!("HTTP/1.1 {status} Fixture\r\n");
        let mut typed = false;
        for (name, value) in step["headers"].as_object().into_iter().flatten() {
            typed |= name.eq_ignore_ascii_case("content-type");
            head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap_or_default()));
        }
        if !typed {
            head.push_str(&format!("content-type: {}\r\n", if events.is_some() { "text/event-stream" } else { "application/json" }));
        }
        let Some(events) = events else {
            let body = body.unwrap_or_default();
            let extra = usize::from(then != "end");
            head.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len() + extra));
            self.write(head.as_bytes()).await?;
            return match then {
                "hang" => self.hang().await,
                "close" => Err(By::Fixture),
                _ => Ok(()),
            };
        };
        head.push_str("transfer-encoding: chunked\r\n\r\n");
        self.write(head.as_bytes()).await?;
        let mut n = 0u64;
        for _ in 0..step["repeat"].as_u64().unwrap_or(1) {
            for event in events {
                if n > 0 {
                    self.pause(delay).await?;
                }
                n += 1;
                let event = event.as_str().unwrap_or_default();
                let event = if event.starts_with("event:") || event.starts_with("data:") { format!("{event}\n\n") } else { format!("data: {event}\n\n") };
                self.write(format!("{:x}\r\n{event}\r\n", event.len()).as_bytes()).await?;
                self.server.log(self.number, "event", json!({"n": n}));
            }
        }
        match then {
            "hang" => self.hang().await,
            "close" => Err(By::Fixture),
            _ => self.write(b"0\r\n\r\n").await,
        }
    }

    async fn serve(&mut self) -> Result<(), By> {
        loop {
            let ask = self.request().await?;
            let body = String::from_utf8_lossy(&ask.body).into_owned();
            self.server.log(self.number, "request", json!({"method": ask.method, "path": ask.path, "headers": ask.headers, "body": body}));
            let parsed: Value = serde_json::from_slice(&ask.body).unwrap_or_default();
            let path = ask.path.split('?').next().unwrap_or_default();
            let step = match &self.server.script {
                Some(steps) => {
                    let mut steps = steps.lock().unwrap_or_else(|e| e.into_inner());
                    let fits = |s: &Value| s["path"] == path && (s["model"].is_null() || s["model"] == parsed["model"]);
                    steps.iter_mut().find(|(used, s)| !used && fits(s)).map(|(used, s)| {
                        *used = true;
                        s.clone()
                    })
                }
                None => scripted(path, &parsed),
            };
            self.answer(&step.unwrap_or_else(|| json!({"status": 599, "body": ""}))).await?;
        }
    }
}

/// What the scripted model says to the last message.
enum Say {
    Text(String),
    /// Name and arguments.
    Calls(Vec<(String, String)>),
}

/// A request in one shape for all three formats.
struct Talk {
    /// The results the request ends with, if it ends with any.
    results: Vec<String>,
    users: Vec<String>,
    tools: Vec<String>,
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| if matches!(p["type"].as_str(), Some("image_url" | "image" | "input_image")) { "<image>" } else { p["text"].as_str().unwrap_or_default() })
            .collect(),
        _ => String::new(),
    }
}

fn talk(path: &str, body: &Value) -> Option<Talk> {
    let mut t = Talk { results: vec![], users: vec![], tools: vec![] };
    t.tools = body["tools"].as_array().into_iter().flatten().filter_map(|x| x["function"]["name"].as_str().or(x["name"].as_str())).map(str::to_string).collect();
    t.tools.sort();
    if path.ends_with("/chat/completions") {
        for m in body["messages"].as_array()? {
            match m["role"].as_str() {
                Some("tool") => t.results.push(text_of(&m["content"])),
                Some("user") => {
                    let text = text_of(&m["content"]);
                    // A picture in a tool result follows as a user message of its own.
                    match t.results.last_mut().filter(|_| text.contains("<image>")) {
                        Some(last) => last.push_str(&text),
                        None => {
                            t.results.clear();
                            t.users.push(text);
                        }
                    }
                }
                _ => t.results.clear(),
            }
        }
    } else if path.ends_with("/responses") {
        for m in body["input"].as_array()? {
            match (m["type"].as_str(), m["role"].as_str()) {
                (Some("function_call_output"), _) => t.results.push(text_of(&m["output"])),
                (_, Some("user")) => {
                    t.results.clear();
                    t.users.push(text_of(&m["content"]));
                }
                (Some("function_call"), _) => {}
                _ => t.results.clear(),
            }
        }
    } else if path.ends_with("/messages") {
        for m in body["messages"].as_array()? {
            let results: Vec<String> = m["content"].as_array().into_iter().flatten().filter(|p| p["type"] == "tool_result").map(|p| text_of(&p["content"])).collect();
            if !results.is_empty() {
                t.results = results;
            } else {
                t.results.clear();
                if m["role"] == "user" {
                    t.users.push(text_of(&m["content"]));
                }
            }
        }
    } else {
        return None;
    }
    Some(t)
}

fn say(t: &Talk) -> Say {
    if !t.results.is_empty() {
        return Say::Text(format!("tool said: {}", t.results.join(" | ")));
    }
    let last = t.users.last().map(String::as_str).unwrap_or_default();
    let (word, rest) = last.split_once(' ').unwrap_or((last, ""));
    if word == "TOOL" {
        let (name, given) = rest.split_once(' ').unwrap_or((rest, "{}"));
        return Say::Calls(vec![(name.into(), given.into())]);
    }
    if word == "TOOLS" {
        let calls: Vec<Value> = serde_json::from_str(rest).unwrap_or_default();
        return Say::Calls(
            calls
                .into_iter()
                .map(|mut c| {
                    if let Some(times) = c["times"].as_u64() {
                        let content = c["input"]["content"].as_str().unwrap_or_default().repeat(times as usize);
                        c["input"]["content"] = content.into();
                    }
                    (c["name"].as_str().unwrap_or_default().into(), c["input"].to_string())
                })
                .collect(),
        );
    }
    Say::Text(format!("{last} tools={} users={}", t.tools.join(","), t.users.len()))
}

fn pieces(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(chars.len().div_ceil(MAX_PIECES).max(PIECE)).map(|c| c.iter().collect()).collect()
}

fn completions(say: &Say, call: &str) -> Vec<String> {
    let chunk = |delta: Value, finish: Value, usage: Value| {
        json!({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "m1", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}], "usage": usage}).to_string()
    };
    let mut out = vec![chunk(json!({"role": "assistant"}), Value::Null, Value::Null)];
    let finish = match say {
        Say::Text(text) => {
            out.extend(pieces(text).iter().map(|p| chunk(json!({"content": p}), Value::Null, Value::Null)));
            "stop"
        }
        Say::Calls(calls) => {
            for (i, (name, arguments)) in calls.iter().enumerate() {
                out.push(chunk(json!({"tool_calls": [{"index": i, "id": format!("{call}-{i}"), "type": "function", "function": {"name": name, "arguments": ""}}]}), Value::Null, Value::Null));
                out.push(chunk(json!({"tool_calls": [{"index": i, "function": {"arguments": arguments}}]}), Value::Null, Value::Null));
            }
            "tool_calls"
        }
    };
    out.push(chunk(json!({}), finish.into(), json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2})));
    out.push("[DONE]".into());
    out
}

fn named(mut event: Value, kind: &str) -> String {
    event["type"] = kind.into();
    format!("event: {kind}\ndata: {event}")
}

fn responses(say: &Say, call: &str) -> Vec<String> {
    let mut out = vec![named(json!({"response": {"id": "resp_x", "status": "in_progress"}}), "response.created")];
    let mut add = |i: usize, item: Value, deltas: Vec<(&str, Value)>, done: Value| {
        out.push(named(json!({"output_index": i, "item": item}), "response.output_item.added"));
        for (kind, mut delta) in deltas {
            delta["output_index"] = i.into();
            out.push(named(delta, kind));
        }
        out.push(named(json!({"output_index": i, "item": done}), "response.output_item.done"));
    };
    match say {
        Say::Text(text) => {
            let item = |content: Value| json!({"type": "message", "id": format!("msg_{call}"), "role": "assistant", "status": "completed", "content": content});
            let mut deltas = vec![("response.content_part.added", json!({"content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}}))];
            deltas.extend(pieces(text).into_iter().map(|p| ("response.output_text.delta", json!({"content_index": 0, "delta": p}))));
            add(0, item(json!([])), deltas, item(json!([{"type": "output_text", "text": text, "annotations": []}])));
        }
        Say::Calls(calls) => {
            for (i, (name, arguments)) in calls.iter().enumerate() {
                let item = |arguments: &str| json!({"type": "function_call", "id": format!("fc_{call}_{i}"), "call_id": format!("call_{call}_{i}"), "name": name, "arguments": arguments});
                let deltas = vec![("response.function_call_arguments.delta", json!({"delta": arguments})), ("response.function_call_arguments.done", json!({"arguments": arguments}))];
                add(i, item(""), deltas, item(arguments));
            }
        }
    }
    let usage = json!({"input_tokens": 1, "output_tokens": 1, "total_tokens": 2, "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}});
    out.push(named(json!({"response": {"id": "resp_x", "status": "completed", "usage": usage}}), "response.completed"));
    out
}

fn messages(say: &Say, call: &str) -> Vec<String> {
    let message = json!({"id": "msg_x", "type": "message", "role": "assistant", "model": "m1", "content": [], "stop_reason": null, "usage": {"input_tokens": 1, "output_tokens": 1}});
    let mut out = vec![named(json!({"message": message}), "message_start")];
    let mut add = |i: usize, block: Value, deltas: Vec<Value>| {
        out.push(named(json!({"index": i, "content_block": block}), "content_block_start"));
        out.extend(deltas.into_iter().map(|d| named(json!({"index": i, "delta": d}), "content_block_delta")));
        out.push(named(json!({"index": i}), "content_block_stop"));
    };
    let reason = match say {
        Say::Text(text) => {
            add(0, json!({"type": "text", "text": ""}), pieces(text).into_iter().map(|p| json!({"type": "text_delta", "text": p})).collect());
            "end_turn"
        }
        Say::Calls(calls) => {
            for (i, (name, arguments)) in calls.iter().enumerate() {
                add(i, json!({"type": "tool_use", "id": format!("toolu_{call}_{i}"), "name": name, "input": {}}), vec![json!({"type": "input_json_delta", "partial_json": arguments})]);
            }
            "tool_use"
        }
    };
    out.push(named(json!({"delta": {"stop_reason": reason, "stop_sequence": null}, "usage": {"output_tokens": 1}}), "message_delta"));
    out.push(named(json!({}), "message_stop"));
    out
}

/// The answer of the scripted model, as a step.
fn scripted(path: &str, body: &Value) -> Option<Value> {
    let t = talk(path, body)?;
    let say = say(&t);
    // Call ids must differ between the turns of one conversation.
    let call = format!("c{}", body["messages"].as_array().or(body["input"].as_array()).map_or(0, Vec::len));
    let events = if path.ends_with("/chat/completions") {
        completions(&say, &call)
    } else if path.ends_with("/responses") {
        responses(&say, &call)
    } else {
        messages(&say, &call)
    };
    Some(json!({"events": events, "delayMs": PIECE_DELAY_MS}))
}

fn tls(cert: &str, key: &str) -> Result<TlsAcceptor, Box<dyn std::error::Error>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, PrivateKeyDer::from_pem_file(key)?)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

fn serve<S: AsyncRead + AsyncWrite + Send + 'static>(server: Arc<Server>, number: u64, stream: S) -> impl std::future::Future<Output = ()> + Send {
    async move {
        let (from, to) = tokio::io::split(stream);
        let mut conn = Conn { server: server.clone(), number, from, to, seen: vec![], total: 0, logged: Instant::now() };
        let Err(by) = conn.serve().await else { return };
        if conn.total > 0 {
            conn.report();
        }
        server.log(number, "close", json!({"by": match by { By::Peer => "peer", By::Fixture => "self" }}));
        let _ = conn.to.shutdown().await;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (mut port_file, mut log, mut script, mut scripted, mut cert, mut key) = (None, None, None, false, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port-file" => port_file = args.next(),
            "--log" => log = args.next(),
            "--script" => script = args.next(),
            "--scripted" => scripted = true,
            "--tls-cert" => cert = args.next(),
            "--tls-key" => key = args.next(),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let (Some(port_file), Some(log)) = (port_file, log) else { return Err("--port-file and --log are needed".into()) };
    if scripted == script.is_some() {
        return Err("give --script or --scripted".into());
    }
    let script = match script {
        Some(file) => Some(Mutex::new(serde_json::from_slice::<Vec<Value>>(&std::fs::read(file)?)?.into_iter().map(|s| (false, s)).collect())),
        None => None,
    };
    let tls = match (cert, key) {
        (Some(cert), Some(key)) => Some(tls(&cert, &key)?),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
    let server = Arc::new(Server { log: Mutex::new(File::options().create(true).append(true).open(log)?), script });
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        // Renamed into place, so that a reader never sees half a number.
        let part = format!("{port_file}.part");
        std::fs::write(&part, listener.local_addr()?.port().to_string())?;
        std::fs::rename(part, &port_file)?;
        for number in 1.. {
            let (stream, _) = listener.accept().await?;
            server.log(number, "open", json!({}));
            let (server, tls) = (server.clone(), tls.clone());
            tokio::spawn(async move {
                match tls {
                    None => serve(server, number, stream).await,
                    Some(tls) => match tls.accept(stream).await {
                        Ok(stream) => serve(server, number, stream).await,
                        Err(_) => server.log(number, "close", json!({"by": "peer"})),
                    },
                }
            });
        }
        Ok(())
    })
}
