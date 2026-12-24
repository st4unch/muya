//! The gateway layer of the sidecar (PRD docs/prd-mcp-gateway.md): the three meta-tools `search_tools`,
//! `describe_tool` and `run_tool`, and the tool-mode filter of `tools/list`. Keyword search and description
//! work in process. Opt-in model search consults the broker after ranking locally.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use muya_tool_catalog::{clip_query, digest, entries, split_id, suggestions, model_candidates, weak_hits, CatalogEntry, Index, ReplyFormat, SearchMode, SearchModel, SEARCH_TIMEOUT, SERVER};
use serde_json::{json, Map, Value};

use super::{handle_tools_call, reject_unknown_args, tool_ok};

/// The tools `compact` mode lists, in this order (D36).
const COMPACT_TOOLS: [&str; 9] = ["search_tools", "describe_tool", "run_tool", "muya_agent", "list_sessions", "list_terminals", "send_to_session", "usage", "set_reply_format"];

const SEARCH_DESCRIPTION: &str = "Find Muya tools by what they do. Give a short plain-language query; the answer lists up to limit matching tools (default 5, at most 10) by id (muya.<tool>), with the input schema of the first three. A tool that is in your tool list is called directly by its name; use run_tool only for a tool that is not in your tool list. Catalog: ";
const DESCRIBE_DESCRIPTION: &str = "Return the description and input schema of one Muya tool by its id (muya.<tool>), as found with search_tools. A tool that is in your tool list already shows its schema there.";
const RUN_DESCRIPTION: &str = "Run a Muya tool by its id (muya.<tool>) with the arguments its schema declares; the result is exactly what the tool itself returns. Use it only for a tool that is not in your tool list: a tool that is listed must be called directly by its name, so that permission rules and hooks written for that name apply.";

/// The three meta-tool objects. None of the schemas carries `additionalProperties`: a stray top-level key is
/// ignored (D40).
pub fn meta_tools_json() -> Vec<Value> {
    vec![
        json!({
            "name": "search_tools",
            "description": format!("{SEARCH_DESCRIPTION}{}", digest()),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What you want to do, in plain words." },
                    "limit": { "type": "integer", "description": "How many tools to return: 1 to 10, default 5." }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "describe_tool",
            "description": DESCRIBE_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Tool id, muya.<tool>." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "run_tool",
            "description": RUN_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Tool id, muya.<tool>." },
                    "arguments": { "type": "object", "description": "The tool's own arguments, as its input schema declares them. Default {}." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "set_reply_format",
            "description": "Set the shared Muya MCP tool reply format. TOON uses compact text. JSON restores legacy text and structured content. Applies on the next tool call. The process environment may override the setting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "format": { "type": "string", "enum": ["toon", "json"] }
                },
                "required": ["format"],
                "additionalProperties": false
            }
        }),
    ]
}

/// The full static list: 45 classic tools, the Muya 5 tools (the agent MCP tools and list_terminals), then the gateway meta-tools and reply format control.
pub fn full_tools_list() -> Value {
    let mut list = muya_tool_catalog::muya_tools_json();
    if let Some(tools) = list["tools"].as_array_mut() {
        tools.extend(muya_tool_catalog::native_tools_json()["tools"].as_array().cloned().unwrap_or_default());
        tools.extend(meta_tools_json());
    }
    list
}

/// `mcpToolMode` of `~/.claude/muya-app.json`, read leniently: anything unreadable, unknown or not a string
/// means `full` (D8, D38). A run the scheduler started has `MUYA_SCHEDULE=1` in its environment (both spawn paths
/// of `muya-core::schedules` set it) and keeps the Full list whatever the file says (docs/prd-mcp-gateway-card.md D16).
fn compact_mode() -> bool {
    if std::env::var("MUYA_SCHEDULE").is_ok_and(|v| v == "1") {
        return false;
    }
    prefs().is_some_and(|v| v.get("mcpToolMode").and_then(Value::as_str) == Some("compact"))
}

pub(super) fn prefs() -> Option<Value> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::Path::new(&home).join(".claude/muya-app.json");
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

thread_local! {
    // A stdio request and its audit record are built in order on the same thread.
    static SEARCH_AUDIT: RefCell<Option<String>> = const { RefCell::new(None) };
    // The broker's note on the last `run_tool` (which tool an alias stood for, what the policy decided).
    static RUN_AUDIT: RefCell<Option<Value>> = const { RefCell::new(None) };
}

/// How long a downstream call may take end to end: up to 45 s for the operator's approval, then the 60 s the
/// broker allows the tool itself, and a margin.
const RUN_WAIT: Duration = Duration::from_secs(115);

/// Take the broker's audit note out of a `gw.run` reply, so the agent never sees it.
fn take_run_audit(reply: &mut Value) -> Option<Value> {
    reply.as_object_mut()?.remove("muyaAudit")
}

/// When the broker is missing there is no model path. Once connected, an incomplete
/// reply is a silent fallback and the total wait is bounded even for a partial line.
fn broker_rerank(mut stream: UnixStream, query: &str) -> Option<Value> {
    let deadline = Instant::now() + SEARCH_TIMEOUT + Duration::from_millis(100);
    stream.set_write_timeout(Some(Duration::from_millis(30))).ok()?;
    let mut request = json!({"op": "gw.rerank", "query": query}).to_string();
    request.push('\n');
    stream.write_all(request.as_bytes()).ok()?;
    let mut reply = Vec::new();
    let mut buf = [0u8; 1024];
    while reply.len() < 4096 {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining.max(Duration::from_millis(1)))).ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        if let Some(end) = buf[..n].iter().position(|&b| b == b'\n') {
            reply.extend_from_slice(&buf[..end]);
            return serde_json::from_slice(&reply).ok();
        }
        reply.extend_from_slice(&buf[..n]);
    }
    None
}

/// What `tools/list` answers: the full list, or the nine tools of `compact` mode. Only the listing is
/// filtered; `tools/call` dispatches every tool in both modes.
pub fn listed_tools() -> Value {
    let mut full = full_tools_list();
    if let Some(given) = attached() {
        if let Some(tools) = full["tools"].as_array_mut() {
            tools.retain(|t| given.iter().any(|g| t["name"] == **g));
        }
        return full;
    }
    if !compact_mode() {
        return full;
    }
    let all = full["tools"].as_array().cloned().unwrap_or_default();
    let tools: Vec<Value> = COMPACT_TOOLS
        .iter()
        .filter_map(|n| all.iter().find(|t| t["name"] == *n).cloned())
        .collect();
    json!({ "tools": tools })
}

/// Inside a background agent (`--agent`): the names of the Muya tools attached to it. The broker knows them and checks every call
/// again; without an answer there are none. `None` in every other session.
pub fn attached() -> Option<&'static [String]> {
    static GIVEN: OnceLock<Option<Vec<String>>> = OnceLock::new();
    GIVEN
        .get_or_init(|| {
            std::env::args().nth(1).filter(|a| a == "--agent")?;
            let reply = super::app_call(&json!({"op": "background_tools"})).unwrap_or_default();
            Some(serde_json::from_value(reply["tools"].clone()).unwrap_or_default())
        })
        .as_deref()
}

fn catalog() -> &'static [CatalogEntry] {
    static ENTRIES: OnceLock<Vec<CatalogEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| entries().into_iter().filter(|e| attached().is_none_or(|a| a.contains(&e.name))).collect())
}

/// Built on the first search, never at startup.
fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| Index::new(catalog()))
}

struct Snapshot {
    path: PathBuf,
    modified: std::time::SystemTime,
    size: u64,
    inode: u64,
    servers: Vec<String>,
    entries: Vec<CatalogEntry>,
    index: Index,
}

fn with_catalog<R>(f: impl FnOnce(&[CatalogEntry], &Index, &[String]) -> R) -> R {
    thread_local! {
        static VIEW: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
    }
    let open = || {
        let path = PathBuf::from(std::env::var_os("HOME")?).join(".claude/muya-gateway-tools.json");
        let meta = std::fs::metadata(&path).ok()?;
        let modified = meta.modified().ok()?;
        (meta.len() <= 5 * 1024 * 1024).then_some((path, modified, meta.len(), meta.ino()))
    };
    let Some((path, modified, size, inode)) = open() else { return f(catalog(), index(), &[]); };
    VIEW.with(|view| {
        let mut view = view.borrow_mut();
        if !view.as_ref().is_some_and(|v| v.path == path && v.modified == modified && v.size == size && v.inode == inode) {
            let read = || {
                let mut bytes = Vec::new();
                std::fs::File::open(&path).ok()?.take(5 * 1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
                if bytes.len() > 5 * 1024 * 1024 { return None; }
                let mut raw: Value = serde_json::from_slice(&bytes).ok()?;
                let remote: Vec<CatalogEntry> = serde_json::from_value(raw["entries"].take()).ok()?;
                let servers: Vec<String> = serde_json::from_value(raw["servers"].take()).ok()?;
                let entries: Vec<_> = catalog().iter().cloned().chain(remote).collect();
                let index = Index::new(&entries);
                Some(Snapshot { path, modified, size, inode, servers, entries, index })
            };
            *view = read();
        }
        match view.as_ref() {
            Some(v) => f(&v.entries, &v.index, &v.servers),
            None => f(catalog(), index(), &[]),
        }
    })
}

fn downstream_id(id: &str) -> bool {
    let Some((server, tool)) = split_id(id) else { return false; };
    !server.is_empty() && !tool.is_empty() && server != SERVER && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && with_catalog(|_, _, servers| servers.iter().any(|name| server == name))
}

fn downstream_call(request: Value, timeout: Duration) -> Option<Value> {
    let reply = broker_json(request, timeout)?;
    reply.get("content")?.as_array()?;
    Some(reply)
}

pub(crate) fn broker_json(request: Value, timeout: Duration) -> Option<Value> {
    let request = super::notices::ask(request);
    let mut stream = UnixStream::connect(super::app_socket_path()).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(200))).ok()?;
    writeln!(stream, "{request}").ok()?;
    let mut line = Vec::new();
    BufReader::new(stream).take(512 * 1024).read_until(b'\n', &mut line).ok()?;
    serde_json::from_slice(&line).ok().map(super::notices::keep)
}

/// A meta-tool error: `isError: true`, `structuredContent.error = {kind, message, hint, ...extra}`.
fn gw_error(kind: &str, message: String, hint: &str, extra: Vec<(&str, Value)>) -> Value {
    let mut err = Map::new();
    err.insert("kind".into(), json!(kind));
    err.insert("message".into(), json!(message));
    err.insert("hint".into(), json!(hint));
    for (k, v) in extra {
        err.insert(k.into(), v);
    }
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
        "structuredContent": { "error": Value::Object(err) }
    })
}

fn invalid_arguments(message: String, hint: &str, extra: Vec<(&str, Value)>) -> Value {
    gw_error("invalid_arguments", message, hint, extra)
}

/// An integer as JSON gives it: any number with a zero fraction; very large values saturate.
fn as_integer(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if v.is_u64() {
        return Some(i64::MAX);
    }
    v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)
}

fn search_tools(args: &Value) -> Value {
    let Some(query) = args.get("query").and_then(Value::as_str) else {
        return invalid_arguments(
            "search_tools needs 'query', a string".into(),
            "Describe what you want to do in a few words, for example {\"query\":\"copy a file to a server\"}.",
            vec![],
        );
    };
    let limit = match args.get("limit") {
        None | Some(Value::Null) => 5,
        Some(v) => match as_integer(v) {
            Some(n) => n.clamp(1, 10) as usize,
            None => {
                return invalid_arguments("'limit' must be an integer".into(), "Use a whole number from 1 to 10.", vec![]);
            }
        },
    };
    with_catalog(|entries, index, _| rank_tools(entries, index, query, limit))
}

fn rank_tools(entries: &[CatalogEntry], index: &Index, query: &str, limit: usize) -> Value {
    let query = clip_query(query);
    let setting = prefs().and_then(|p| SearchModel::from_value(p.get("mcpSearchModel")?.clone()));
    let ranked = index.ranked(&query, if setting.is_some() { 20 } else { limit });
    let mut hits: Vec<&CatalogEntry> = ranked.iter().take(limit).map(|hit| &entries[hit.index]).collect();
    let mut mode = setting.as_ref().map(|_| "keyword");
    SEARCH_AUDIT.set(None);
    if let Some(setting) = setting.filter(|s| s.mode == SearchMode::Always || weak_hits(&ranked)) {
        if let Ok(stream) = UnixStream::connect(super::app_socket_path()) {
            let reply = broker_rerank(stream, &query);
            let candidates = model_candidates(entries, &ranked);
            let mut seen = HashSet::new();
            let model_hits: Vec<_> = reply.iter()
                .flat_map(|r| r["ids"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .filter(|id| seen.insert(*id))
                .filter_map(|id| candidates.iter().find(|entry| entry.id == id).copied())
                .take(limit)
                .collect();
            // A broker with no active setting or an older broker keeps the plain keyword result.
            if reply.is_none() || reply.as_ref().is_some_and(|r| r["searchMode"].is_string()) {
                if model_hits.is_empty() {
                    mode = Some("keyword_fallback");
                } else {
                    hits = model_hits;
                    mode = Some("model");
                }
                SEARCH_AUDIT.set(reply.as_ref().and_then(|r| r["auditReceipt"].as_str()).map(str::to_owned));
            }
        }
    }
    let finish = |text, hits: Vec<Value>| {
        let mut structured = json!({"hits": hits});
        if let Some(mode) = mode {
            structured["searchMode"] = json!(mode);
        }
        tool_ok(text, Some(structured))
    };
    if hits.is_empty() {
        return finish("No matching tools.".into(), vec![]);
    }
    let legacy = super::text_output::legacy();
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for (n, entry) in hits.iter().enumerate() {
        let access = if entry.read_only {
            Some("read-only")
        } else if entry.destructive == Some(true) {
            Some("destructive")
        } else {
            None
        };
        let limit = if legacy { 120 } else { 100 };
        let mut desc: String = entry.description.chars().take(limit).collect();
        if desc.len() < entry.description.len() {
            desc.push_str("...");
        }
        if legacy {
            let flag = access.map(|flag| format!(" [{flag}]")).unwrap_or_default();
            lines.push(format!("{}. {}{flag} - {desc}", n + 1, entry.id));
        } else {
            rows.push(json!({"id": entry.id, "access": access, "description": desc}));
        }
    }
    let text = if legacy {
        lines.join("\n")
    } else {
        super::text_output::list("hits", &rows).expect("search text rows contain only scalars")
    };
    let hits_json: Vec<Value> = hits.iter().enumerate().map(|(n, e)| e.to_json(n < 3)).collect();
    finish(text, hits_json)
}

/// Caller-supplied text echoed into a message is cut, so a huge id cannot make a huge reply.
fn shown(text: &str) -> String {
    let head: String = text.chars().take(128).collect();
    if head.len() < text.len() { format!("{head}...") } else { head }
}

/// Resolve `muya.<tool>` to a catalog entry, or the typed error result.
fn resolve(id: &str) -> Result<&'static CatalogEntry, Value> {
    let entries = catalog();
    let not_found = |given: &str| {
        let near = suggestions(given, entries);
        gw_error(
            "not_found",
            format!("No tool with id '{}'. Nearest ids: {}", shown(id), near.join(", ")),
            "Find an id with search_tools; ids look like muya.<tool>.",
            vec![("suggestions", json!(near))],
        )
    };
    match split_id(id) {
        None => Err(not_found(id)),
        Some(("", _)) => Err(not_found(id)),
        Some((server, _)) if server != SERVER => Err(gw_error(
            "server_unavailable",
            format!("Server '{}' is not available.", shown(server)),
            "Only the server 'muya' exists here; its tool ids look like muya.<tool>.",
            vec![],
        )),
        Some((_, tool)) => entries.iter().find(|e| e.name == tool).ok_or_else(|| not_found(tool)),
    }
}

fn id_arg(tool: &str, args: &Value) -> Result<String, Value> {
    match args.get("id").and_then(Value::as_str) {
        Some(id) => Ok(id.to_string()),
        None => Err(invalid_arguments(
            format!("{tool} needs 'id', a string"),
            "Use an id as found with search_tools, for example muya.ssh_run.",
            vec![],
        )),
    }
}

fn description_json(description: &str) -> String {
    json!({"description": description}).to_string()
}

fn describe_tool(args: &Value) -> Value {
    let id = match id_arg("describe_tool", args) {
        Ok(id) => id,
        Err(e) => return e,
    };
    if downstream_id(&id) {
        if let Some(mut reply) = downstream_call(json!({"op":"gw.describe","id":id}), Duration::from_secs(2)) {
            if !super::text_output::legacy() && reply["isError"] == false {
                let tool = &reply["structuredContent"]["tool"];
                if let Some(description) = tool["description"].as_str() {
                    let text = description_json(description);
                    if let Some(block) = reply["content"].get_mut(0).filter(|b| b["type"] == "text") {
                        block["text"] = text.into();
                    }
                }
            }
            return reply;
        }
    }
    match resolve(&id) {
        Ok(e) => {
            let text = if super::text_output::legacy() {
                format!("{} - {}", e.id, e.description)
            } else {
                description_json(&e.description)
            };
            tool_ok(text, Some(json!({ "tool": e.to_json(true) })))
        }
        Err(e) => e,
    }
}

/// Dispatch the target through the very path a direct call takes (D39): the direct path's own undeclared-key
/// check, then `handle_tools_call`. No other refusal; the reply is the target's own, JSON-RPC errors included.
fn run_tool(args: &Value) -> Result<Value, (i64, String)> {
    let id = match id_arg("run_tool", args) {
        Ok(id) => id,
        Err(e) => return Ok(super::render_tool_result("run_tool", e)),
    };
    if downstream_id(&id) {
        let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
        RUN_AUDIT.set(None);
        if let Some(mut reply) = downstream_call(json!({"op":"gw.run","id":id,"arguments":arguments}), RUN_WAIT) {
            RUN_AUDIT.set(take_run_audit(&mut reply));
            return Ok(reply);
        }
    }
    let entry = match resolve(&id) {
        Ok(e) => e,
        Err(e) => return Ok(super::render_tool_result("run_tool", e)),
    };
    // A value that is not an object is handed over as it is, which is what a direct call does with it.
    let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if let Err(message) = reject_unknown_args(&entry.name, &arguments) {
        return Ok(super::render_tool_result("run_tool", invalid_arguments(
            message,
            "Remove the argument, or check the schema in error.schema.",
            vec![("schema", entry.input_schema.clone())],
        )));
    }
    handle_tools_call(&json!({ "name": entry.name, "arguments": arguments }))
}

fn set_reply_format(args: &Value) -> Value {
    let Some(saved) = args["format"].as_str().and_then(ReplyFormat::parse) else {
        return invalid_arguments("set_reply_format requires format \"toon\" or \"json\".".into(), "Provide a supported format.", vec![]);
    };
    let reply = broker_json(json!({"op":"gw.set_reply_format","format":saved}), Duration::from_secs(2));
    if !reply.as_ref().is_some_and(|reply| reply["ok"] == true) {
        return super::tool_error("Could not save the MCP reply format.");
    }
    let effective = super::text_output::with_env_override(saved);
    let payload = json!({"format":effective, "savedFormat":saved, "overridden":effective != saved});
    tool_ok(payload.to_string(), Some(payload))
}

/// The arm of `handle_tools_call` for gateway actions; `None` for any other name.
pub fn call_meta(name: &str, args: &Value) -> Option<Result<Value, (i64, String)>> {
    match name {
        "search_tools" => Some(Ok(super::render_tool_result(name, search_tools(args)))),
        "describe_tool" => Some(Ok(super::render_tool_result(name, describe_tool(args)))),
        "run_tool" => Some(run_tool(args)),
        "set_reply_format" => Some(Ok(super::render_tool_result(name, set_reply_format(args)))),
        _ => None,
    }
}

/// The broker's own refusal (`Failure::reply` in muya-core) as `(kind, message)`. Only those two broker-written
/// fields are passed on, bounded; anything else in the reply stays inside Muya.
fn broker_failure(reply: &Value) -> Option<(String, String)> {
    let error = &reply["structuredContent"]["error"];
    let kind = error["kind"].as_str().filter(|k| !k.is_empty())?;
    let message = error["message"].as_str().filter(|m| !m.is_empty())?;
    Some((kind.chars().take(64).collect(), message.chars().take(512).collect()))
}

/// A client-owned MCP entry uses this stdio endpoint when its credentials must
/// stay in Muya's vault. The real server receives credentials only inside muyad.
pub fn client_stdio(server: &str) {
    use std::io::{BufRead, Write};
    if server.is_empty() || server.len() > 48
        || !server.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return;
    }
    let mut output = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue; };
        let Some(id) = request.get("id") else { continue; };
        let reply = match request["method"].as_str() {
            Some("initialize") => Some(json!({
                "protocolVersion":super::negotiate_protocol(request["params"]["protocolVersion"].as_str()),
                "capabilities":{"tools":{}},
                "serverInfo":{"name":server,"version":"1"}
            })),
            Some("ping") => Some(json!({})),
            Some("tools/list") => broker_json(json!({"op":"gw.client_tools","id":server}), Duration::from_secs(12)),
            Some("tools/call") => {
                let Some(tool) = request["params"]["name"].as_str() else { continue; };
                let arguments = request["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
                downstream_call(json!({"op":"gw.client_run","id":format!("{server}.{tool}"),"arguments":arguments}), RUN_WAIT)
                    .map(|mut reply| { take_run_audit(&mut reply); reply })
            }
            _ => None,
        };
        let response = match reply {
            Some(value) if request["method"] != "tools/list" || value["isError"] != true =>
                json!({"jsonrpc":"2.0","id":id,"result":value}),
            // The broker answered with its own refusal (e.g. egress_blocked): show that, not "unavailable".
            reply => match reply.as_ref().and_then(broker_failure) {
                Some((kind, message)) =>
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":message,"data":{"kind":kind}}}),
                None => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"Muya's client relay is unavailable."}}),
            },
        };
        if writeln!(output, "{response}").and_then(|()| output.flush()).is_err() {
            return;
        }
    }
}

// ---- audit record (§6.1, "Audit record by case") --------------------------------------------------------------

fn json_type(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => "null",
    }
}

/// `{type, len?}` for each of `declared` that is present in `given`; no value is read beyond its type and length.
fn summarize(given: Option<&Map<String, Value>>, declared: &[&str]) -> Value {
    let mut out = Map::new();
    if let Some(given) = given {
        for key in declared {
            let Some(v) = given.get(*key) else { continue };
            let mut e = Map::new();
            e.insert("type".into(), json!(json_type(v)));
            let len = match v {
                Value::String(s) => Some(s.chars().count()),
                Value::Array(a) => Some(a.len()),
                Value::Object(o) => Some(o.len()),
                _ => None,
            };
            if let Some(n) = len {
                e.insert("len".into(), json!(n));
            }
            out.insert((*key).to_string(), Value::Object(e));
        }
    }
    Value::Object(out)
}

/// The `error.kind` of a meta-tool error result, if it is one.
fn error_kind(result: &Value, muya_authored: bool) -> Option<String> {
    if result["isError"] != true {
        return None;
    }
    if let Some(kind) = result["structuredContent"]["error"]["kind"].as_str() {
        return Some(kind.into());
    }
    // The second block of a schema-less Muya error carries the original typed details.
    let text = muya_authored.then(|| result["content"][1]["text"].as_str()).flatten()?;
    let details: Value = serde_json::from_str(text).ok()?;
    details["error"]["kind"].as_str().map(str::to_owned)
}

/// The record for one `tools/call` of a meta-tool, built after the reply has gone out. `None` for any other tool:
/// direct calls are not audited. Values never enter it; see `muya-core`'s sanitizer for the broker's half.
pub fn audit_record(name: &str, args: &Value, result: &Result<Value, (i64, String)>, started: Instant) -> Option<Value> {
    let top_declared: &[&str] = match name {
        "search_tools" => &["query", "limit"],
        "describe_tool" => &["id"],
        "run_tool" => &["id", "arguments"],
        "set_reply_format" => &["format"],
        _ => return None,
    };
    let top = args.as_object();
    let extra = top.map_or(0, |m| m.keys().filter(|k| !top_declared.contains(&k.as_str())).count());
    let mut id = String::new();
    let mut summary = json!({});
    let mut unknown = 0usize;
    let mut mismatch: Vec<String> = Vec::new();
    let reply = result.as_ref().ok();
    let downstream = args["id"].as_str().filter(|id| downstream_id(id));
    let kind = reply.and_then(|result| error_kind(result, name != "run_tool" || downstream.is_none()));
    let outcome: String = match name {
        "set_reply_format" => {
            id = "muya.set_reply_format".into();
            summary = summarize(top, top_declared);
            match (result, kind.as_deref()) {
                (Err(_), _) => "protocol_error".into(),
                (_, Some("invalid_arguments")) => "invalid_arguments".into(),
                (Ok(_), _) if extra > 0 => "invalid_arguments".into(),
                (Ok(r), _) if r["isError"] == true => "tool_error".into(),
                _ => "ok".into(),
            }
        }
        "search_tools" => {
            summary = summarize(top, top_declared);
            if kind.is_some() { "invalid_arguments".into() } else { "ok".into() }
        }
        "describe_tool" => {
            summary = summarize(top, top_declared);
            match kind.as_deref() {
                Some(k) => k.into(),
                None => {
                    id = top.and_then(|m| m.get("id")).and_then(Value::as_str).and_then(|i| resolve(i).ok()).map(|e| e.id.clone()).unwrap_or_default();
                    "ok".into()
                }
            }
        }
        _ => {
            let given = args.get("arguments");
            let given_obj = given.and_then(Value::as_object);
            let entry = top.and_then(|m| m.get("id")).and_then(Value::as_str).and_then(|i| resolve(i).ok());
            match entry {
                None => {
                    unknown = given_obj.map_or(0, Map::len);
                    kind.as_deref().unwrap_or("invalid_arguments").into()
                }
                Some(e) => {
                    id = e.id.clone();
                    let empty = Map::new();
                    let target = match given {
                        None => Some(&empty),
                        Some(v) => v.as_object(),
                    };
                    if let Some(t) = target {
                        let props = e.input_schema.get("properties").and_then(Value::as_object);
                        let declared: Vec<&str> = props.map(|p| p.keys().map(String::as_str).collect()).unwrap_or_default();
                        summary = summarize(Some(t), &declared);
                        unknown = t.keys().filter(|k| !declared.contains(&k.as_str())).count();
                        mismatch = muya_tool_catalog::validate_args(&e.input_schema, &Value::Object(t.clone()));
                    }
                    match (result, kind.as_deref()) {
                        (Err(_), _) => "protocol_error".into(),
                        (Ok(_), Some("invalid_arguments")) => "invalid_arguments".into(),
                        (Ok(r), _) if r["isError"] == true => "tool_error".into(),
                        _ => "ok".into(),
                    }
                }
            }
        }
    };
    let mut record = json!({
        "op": "gw.record",
        "id": id,
        "via": name,
        "client": super::audit::client(),
        "outcome": outcome,
        "durationMs": started.elapsed().as_millis() as u64,
        "argsSummary": summary,
        "unknownArgCount": unknown + extra,
        "schemaMismatch": mismatch,
    });
    if name == "search_tools" {
        if let Some(search) = SEARCH_AUDIT.take() {
            record["auditReceipt"] = json!(search);
        }
    }
    if matches!(name, "describe_tool" | "run_tool") {
        if let Some(id) = downstream {
            record["id"] = json!(id);
            if name == "run_tool" {
                if let Some(note) = RUN_AUDIT.take() {
                    if let Some(canonical) = note["canonicalTool"].as_str() {
                        record["canonicalTool"] = json!(canonical);
                    }
                    if let Some(decision) = note["decision"].as_str() {
                        record["decision"] = json!(decision);
                    }
                }
                if let Some(bytes) = reply.and_then(|result| serde_json::to_vec(result).ok()).map(|bytes| bytes.len()) {
                    record["resultBytes"] = json!(bytes);
                }
                if let Some(preview) = reply.and_then(|result| result["content"].as_array())
                    .and_then(|content| content.iter().find_map(|part| part["text"].as_str()))
                {
                    record["resultPreview"] = json!(preview.chars().take(240).collect::<String>());
                }
            }
            record["outcome"] = json!(match (reply, kind.as_deref()) {
                (_, Some(kind)) => kind,
                (Some(result), None) if result["isError"] == true => "tool_error",
                (Some(_), None) => "ok",
                _ => "protocol_error",
            });
        }
    }
    Some(record)
}


/// Write the reply line, then — and only then — build the record and offer it to the queue. The order is the
/// point: audit must not stand between a tool's answer and the client (AC-36).
pub fn reply_then_record<W: std::io::Write>(
    out: &mut W,
    reply: &Value,
    record: impl FnOnce() -> Option<Value>,
    offer: impl FnOnce(Value),
) {
    super::write_line(out, reply);
    if let Some(r) = record() {
        offer(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;

    struct Log<'a>(&'a RefCell<Vec<&'static str>>);
    impl Write for Log<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().push("reply");
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn reply_is_written_before_the_record_is_queued() {
        for (name, args) in [("search_tools", json!({"query": "ssh"})), ("describe_tool", json!({"id": "muya.ssh_run"})), ("run_tool", json!({"id": "muya.nope"}))] {
            let events = RefCell::new(Vec::new());
            let result = super::super::handle_tools_call(&json!({"name": name, "arguments": args.clone()}));
            let reply = json!({"jsonrpc": "2.0", "id": 1, "result": result.as_ref().ok()});
            let mut w = Log(&events);
            reply_then_record(
                &mut w,
                &reply,
                || {
                    events.borrow_mut().push("build");
                    audit_record(name, &args, &result, Instant::now())
                },
                |_| events.borrow_mut().push("record"),
            );
            assert_eq!(*events.borrow(), ["reply", "build", "record"], "{name}");
        }
    }

    #[test]
    fn args_summary_has_no_values() {
        let args = json!({"id": "muya.ssh_run", "arguments": {"alias": "SENTINEL-7f3a9c", "command": "echo SENTINEL-7f3a9c", "zz": "SENTINEL-7f3a9c"}});
        let result = Ok(tool_ok("done".into(), None));
        let rec = audit_record("run_tool", &args, &result, Instant::now()).unwrap();
        let text = rec.to_string();
        assert!(!text.contains("SENTINEL"), "{text}");
        assert_eq!(rec["argsSummary"]["alias"], json!({"type": "string", "len": 15}));
        assert_eq!(rec["argsSummary"]["command"], json!({"type": "string", "len": 20}));
        assert_eq!(rec["unknownArgCount"], 1);
        assert_eq!(rec["id"], "muya.ssh_run");
        let q = audit_record("search_tools", &json!({"query": "SENTINEL-7f3a9c"}), &Ok(tool_ok("x".into(), None)), Instant::now()).unwrap();
        assert!(!q.to_string().contains("SENTINEL") && q["argsSummary"]["query"]["len"] == 15 && q["id"] == "");
    }
}
