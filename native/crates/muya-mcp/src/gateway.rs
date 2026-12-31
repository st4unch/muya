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

use muya_tool_catalog::{clip_query, digest, entries, parse_id, suggestions, valid_inner_id, ToolId, model_candidates, weak_hits, CatalogEntry, Index, ReplyFormat, SearchMode, SearchModel, SEARCH_TIMEOUT, SERVER};
use serde_json::{json, Map, Value};

use super::{handle_tools_call, reject_unknown_args, tool_ok};

/// The tools `compact` mode lists, in this order (D36).
const COMPACT_TOOLS: [&str; 9] = ["search_tools", "describe_tool", "run_tool", "muya_agent", "list_sessions", "list_terminals", "send_to_session", "usage", "set_reply_format"];

const SEARCH_DESCRIPTION: &str = "Find Muya and connected MCP tools by what they do, including inner tools of gateways with inner search enabled. Give a short plain-language query. Returns up to limit tools (default 5, max 10). Use the exact id as returned, including <server>::<id> for inner tools. Call tools already in your tool list directly by name. Catalog: ";
const DESCRIBE_DESCRIPTION: &str = "Return the description and input schema of a tool by its exact id from search_tools, including <server>::<id> for inner tools. A tool that is in your tool list already shows its schema there.";
const RUN_DESCRIPTION: &str = "Run a tool by its exact id from search_tools, including <server>::<id> for inner tools, with the arguments its schema declares. Use it only for a tool that is not in your tool list: a tool that is listed must be called directly by its name, so that permission rules and hooks written for that name apply.";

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
                    "id": { "type": "string", "description": "Exact tool id from search_tools." }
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
                    "id": { "type": "string", "description": "Exact tool id from search_tools." },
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

/// A background agent's call can be held in the broker while the Password Store is locked, and the operator is waited for.
const AGENT_WAIT: Duration = Duration::from_secs(2 * 3600);

/// Take the broker's audit note out of a `gw.run` reply, so the agent never sees it.
fn take_run_audit(reply: &mut Value) -> Option<Value> {
    reply.as_object_mut()?.remove("muyaAudit")
}

/// Read a whole broker line within the absolute search deadline, even if bytes trickle in. `None`: no usable answer.
fn broker_line(mut stream: UnixStream, request: Value, deadline: Instant, max: usize) -> Option<Value> {
    stream.set_write_timeout(Some(Duration::from_millis(30))).ok()?;
    writeln!(stream, "{request}").ok()?;
    let mut reply = Vec::new();
    let mut buf = [0u8; 1024];
    while reply.len() < max {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining.max(Duration::from_millis(1)))).ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 { return None; }
        if let Some(end) = buf[..n].iter().position(|&b| b == b'\n') {
            if reply.len() + end > max { return None; }
            reply.extend_from_slice(&buf[..end]);
            return serde_json::from_slice(&reply).ok();
        }
        reply.extend_from_slice(&buf[..n]);
    }
    None
}

/// This definition is never in the public catalog (including `muya.request_tools` through run_tool).
pub(super) fn request_tools_definition() -> &'static Value {
    static DEF: OnceLock<Value> = OnceLock::new();
    DEF.get_or_init(|| json!({
        "name": muya_tool_catalog::REQUEST_TOOLS,
        "description": "Ask the operator for a missing group of Muya tools. Give one sentence explaining why it is needed.",
        "inputSchema": {
            "type": "object", "required": ["group", "reason"], "additionalProperties": false,
            "properties": {
                "group": {"type": "string", "enum": muya_tool_catalog::REQUEST_TOOL_GROUPS.map(|(id, _)| id)},
                "reason": {"type": "string", "maxLength": 200}
            }
        }
    }))
}

/// What `tools/list` answers: the full list, or the nine tools of `compact` mode. Only the listing is
/// filtered; `tools/call` dispatches every tool in both modes.
pub fn listed_tools() -> Value {
    let mut full = full_tools_list();
    if let Some(given) = attached() {
        if let Some(tools) = full["tools"].as_array_mut() {
            tools.retain(|t| given.iter().any(|g| t["name"] == **g));
            if given.iter().any(|g| g == muya_tool_catalog::REQUEST_TOOLS) {
                tools.push(request_tools_definition().clone());
            }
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

/// What is built once with the extra tools and once without them: they can come and go while this process runs.
pub(super) type PerPack<T> = [OnceLock<T>; 2];

pub(super) fn per_pack<T>(both: &'static PerPack<T>, make: impl Fn() -> T) -> &'static T {
    loop {
        let open = muya_tool_catalog::pack().is_some();
        let one = &both[usize::from(open)];
        if let Some(v) = one.get() {
            return v;
        }
        let v = make();
        // They came or went meanwhile: this would be kept under the wrong name.
        if muya_tool_catalog::pack().is_some() == open {
            return one.get_or_init(|| v);
        }
    }
}

/// The tools and the index over them, always of the same moment.
fn catalog() -> &'static (Vec<CatalogEntry>, Index) {
    static BOTH: PerPack<(Vec<CatalogEntry>, Index)> = [const { OnceLock::new() }; 2];
    per_pack(&BOTH, || {
        let all: Vec<_> = entries().into_iter().filter(|e| attached().is_none_or(|a| a.contains(&e.name))).collect();
        let index = Index::new(&all);
        (all, index)
    })
}

struct Snapshot {
    path: PathBuf,
    modified: std::time::SystemTime,
    size: u64,
    inode: u64,
    pack: bool,
    servers: Vec<String>,
    search_inside: bool,
    entries: Vec<CatalogEntry>,
    index: Index,
}

fn with_catalog<R>(f: impl FnOnce(&[CatalogEntry], &Index, &[String], bool) -> R) -> R {
    thread_local! {
        static VIEW: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
    }
    let open = || {
        let path = PathBuf::from(std::env::var_os("HOME")?).join(".claude/muya-gateway-tools.json");
        let meta = std::fs::metadata(&path).ok()?;
        let modified = meta.modified().ok()?;
        (meta.len() <= 5 * 1024 * 1024).then_some((path, modified, meta.len(), meta.ino()))
    };
    let pack = muya_tool_catalog::pack().is_some();
    let Some((path, modified, size, inode)) = open() else { return { let (all, index) = catalog(); f(all, index, &[], false) }; };
    VIEW.with(|view| {
        let mut view = view.borrow_mut();
        if !view.as_ref().is_some_and(|v| v.path == path && v.modified == modified && v.size == size && v.inode == inode && v.pack == pack) {
            let read = || {
                let mut bytes = Vec::new();
                std::fs::File::open(&path).ok()?.take(5 * 1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
                if bytes.len() > 5 * 1024 * 1024 { return None; }
                let mut raw: Value = serde_json::from_slice(&bytes).ok()?;
                let remote: Vec<CatalogEntry> = serde_json::from_value(raw["entries"].take()).ok()?;
                let servers: Vec<String> = serde_json::from_value(raw["servers"].take()).ok()?;
                let search_inside = raw["searchInside"] == true;
                let entries: Vec<_> = catalog().0.iter().cloned().chain(remote).collect();
                let index = Index::new(&entries);
                Some(Snapshot { path, modified, size, inode, pack, servers, search_inside, entries, index })
            };
            *view = read();
        }
        match view.as_ref() {
            Some(v) => f(&v.entries, &v.index, &v.servers, v.search_inside),
            None => { let (all, index) = catalog(); f(all, index, &[], false) },
        }
    })
}

fn downstream_id(id: &str) -> bool {
    match parse_id(id) {
        Some(ToolId::Inner(..)) => true,
        // The id of a call that is still running (muya-core, gateway/downstream/calls.rs).
        Some(ToolId::Server("muya-call", _)) => true,
        Some(ToolId::Server(server, _)) => with_catalog(|_, _, servers, _| servers.iter().any(|name| server == name)),
        _ => false,
    }
}

fn transport_error() -> Value {
    gw_error("transport_error", "Muya's broker connection was unavailable or did not return a reply.".into(),
        "Check that Muya is running before trying again. A lost reply does not mean a call was not sent.", vec![])
}

fn downstream_call(request: Value, timeout: Duration) -> Option<Value> {
    let timeout = if attached().is_some() { AGENT_WAIT } else { timeout };
    let reply = broker_json(request, timeout)?;
    // A refusal before the gateway was reached is the answer, not a reason to look for a tool of Muya's own.
    if let (Some(false), Some(why)) = (reply["ok"].as_bool(), reply["error"].as_str()) {
        return Some(gw_error("forbidden", why.into(), "", vec![]));
    }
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
    if line.last() != Some(&b'\n') { return None; }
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
    // The deadline starts before reading the catalog, and is shared by the two independent searches.
    let deadline = Instant::now() + SEARCH_TIMEOUT - Duration::from_millis(100);
    let query = clip_query(query);
    with_catalog(|entries, index, _, search_inside| {
        let search_inside = search_inside && !muya_tool_catalog::tokenize(&query).is_empty();
        std::thread::scope(|scope| {
            let request = json!({"op":"gw.search_inside", "query":query});
            let nested = search_inside.then(|| scope.spawn(move || {
                let stream = UnixStream::connect(super::app_socket_path()).ok()?;
                broker_line(stream, request, deadline, 520 * 1024)
            }));
            let (local, mode) = rank_tools(entries, index, &query, limit, search_inside, deadline);
            let Some(nested) = nested else {
                let hits: Vec<_> = local.iter().take(limit).enumerate().map(|(i, e)| e.to_json(i < 3)).collect();
                return bounded_search(json!({"hits":hits}), mode, super::text_output::legacy());
            };
            // Without the daemon the tools known here are still found, and the answer says what was not searched.
            let nested = nested.join().ok().flatten().filter(|r| r["hits"].is_array() && r["missing"].is_array())
                .unwrap_or_else(|| json!({"hits":[], "missing":[{"server":SERVER, "reason":"did not answer, so the tools inside connected gateways were not searched"}]}));
            bounded_search(merge(local, nested, limit), mode, super::text_output::legacy())
        })
    })
}

fn rank_tools<'a>(entries: &'a [CatalogEntry], index: &Index, query: &str, limit: usize,
    search_inside: bool, deadline: Instant) -> (Vec<&'a CatalogEntry>, Option<&'static str>) {
    let setting = prefs().and_then(|p| SearchModel::from_value(p.get("mcpSearchModel")?.clone()));
    let ranked = index.ranked(query, if search_inside { entries.len() } else if setting.is_some() { 20 } else { limit });
    let mut hits: Vec<_> = ranked.iter().map(|hit| &entries[hit.index]).collect();
    let mut mode = setting.as_ref().map(|_| "keyword");
    SEARCH_AUDIT.set(None);
    if setting.is_some_and(|s| s.mode == SearchMode::Always || weak_hits(&ranked)) {
        // Without the daemon there is no model to ask, and the keyword search stands.
        let Ok(stream) = UnixStream::connect(super::app_socket_path()) else { return (hits, mode); };
        let reply = broker_line(stream, json!({"op":"gw.rerank", "query":query}), deadline, 4096);
        let candidates = model_candidates(entries, &ranked[..ranked.len().min(20)]);
        let mut seen = HashSet::new();
        let mut model_hits: Vec<_> = reply.iter()
            .flat_map(|r| r["ids"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|id| seen.insert(*id))
            .filter_map(|id| candidates.iter().find(|entry| entry.id == id).copied())
            .collect();
        // The model may time out without the keyword search or the broker itself failing.
        if reply.is_none() || reply.as_ref().is_some_and(|r| r["searchMode"].is_string()) {
            if model_hits.is_empty() {
                mode = Some("keyword_fallback");
            } else {
                if search_inside {
                    model_hits.extend(hits.into_iter().filter(|h| !seen.contains(h.id.as_str())));
                }
                hits = model_hits;
                mode = Some("model");
            }
            SEARCH_AUDIT.set(reply.as_ref().and_then(|r| r["auditReceipt"].as_str()).map(str::to_owned));
        }
    }
    (hits, mode)
}

fn merge(local: Vec<&CatalogEntry>, mut inside: Value, limit: usize) -> Value {
    use std::collections::BTreeMap;
    let mut rows = Vec::new();
    // Keep enough of each local server to fill the answer, without cloning the entire snapshot.
    let mut local_count = BTreeMap::new();
    for (rank, entry) in local.into_iter().enumerate() {
        let count = local_count.entry(&entry.server).or_insert(0);
        if *count >= limit { continue; }
        *count += 1;
        rows.push((rank, false, entry.to_json(rank < 3)));
    }
    let mut inner_rank = BTreeMap::new();
    for row in inside["hits"].take().as_array_mut().into_iter().flatten() {
        let rank = inner_rank.entry(row["server"].as_str().unwrap_or("").to_owned()).or_insert(0);
        rows.push((*rank, true, row.take()));
        *rank += 1;
    }
    rows.sort_by(|a,b| (a.0, a.1, a.2["server"].as_str()).cmp(&(b.0, b.1, b.2["server"].as_str())));
    let mut first = BTreeMap::new();
    for (i, (_, _, hit)) in rows.iter().enumerate() {
        if let Some(server) = hit["server"].as_str() { first.entry(server.to_owned()).or_insert(i); }
    }
    let mut seats: Vec<_> = first.values().copied().take(limit).collect();
    for i in 0..rows.len() {
        if seats.len() == limit { break; }
        if !seats.contains(&i) { seats.push(i); }
    }
    let mut misses = inside["missing"].as_array().cloned().unwrap_or_default();
    let hits: Vec<_> = seats.iter().map(|&i| rows[i].2.take()).collect();
    let mut truncated = inside["truncated"] == true;
    for server in first.keys() {
        if !hits.iter().any(|h| h["server"] == *server) {
            if !misses.iter().any(|m| m["server"] == *server) {
                misses.push(json!({"server":server,"reason":"left out for room"}));
            }
            truncated = true;
        }
    }
    misses.sort_by(|a,b| a["server"].as_str().cmp(&b["server"].as_str()));
    let mut result = json!({"hits":hits,"missing":misses});
    if !inside["source"].is_null() { result["source"] = inside["source"].take(); }
    if truncated { result["truncated"] = json!(true); }
    result
}

fn bounded_search(mut result: Value, mode: Option<&str>, legacy: bool) -> Value {
    // Count the actual reply, including TOON escaping, not just the underlying hit objects.
    const ROOM: usize = 256 * 1024 - 64; // Leave room for the JSON-RPC envelope.
    let mut schemas = result["hits"].as_array().map_or(0, Vec::len);
    loop {
        let reply = search_reply(result.clone(), mode);
        let rendered = super::text_output::render_result("search_tools", reply.clone(), false, legacy);
        if rendered.to_string().len() <= ROOM { return reply; }
        let hits = result["hits"].as_array_mut().unwrap();
        if (0..schemas).rev().any(|i| {
            schemas = i;
            hits[i].as_object_mut().is_some_and(|hit| hit.remove("inputSchema").is_some())
        }) {
            result["truncated"] = json!(true);
            continue;
        }
        let Some(removed) = hits.pop() else { return reply; };
        let server = &removed["server"];
        if !hits.iter().any(|hit| hit["server"] == *server) {
            if !result["missing"].is_array() { result["missing"] = json!([]); }
            let missing = result["missing"].as_array_mut().unwrap();
            if !missing.iter().any(|item| item["server"] == *server) {
                missing.push(json!({"server":server,"reason":"left out for room"}));
                missing.sort_by(|a,b| a["server"].as_str().cmp(&b["server"].as_str()));
            }
        }
        result["truncated"] = json!(true);
    }
}

fn search_reply(mut result: Value, mode: Option<&str>) -> Value {
    if let Some(mode) = mode { result["searchMode"] = json!(mode); }
    let mut lines: Vec<_> = result["hits"].as_array().into_iter().flatten().enumerate().map(|(n, hit)| {
        let access = if hit["readOnly"] == true { " [read-only]" } else if hit["destructive"] == true { " [destructive]" } else { "" };
        let description = hit["description"].as_str().unwrap_or("");
        let mut desc: String = description.chars().take(120).collect();
        if desc.len() < description.len() { desc.push_str("..."); }
        format!("{}. {}{access} - {desc}", n + 1, hit["id"].as_str().unwrap_or(""))
    }).collect();
    if lines.is_empty() { lines.push("No matching tools.".into()); }
    if let Some(source) = result["source"].as_str() { lines.insert(0, source.into()); }
    for miss in result["missing"].as_array().into_iter().flatten() {
        lines.push(format!("{}: {}", miss["server"].as_str().unwrap_or(""), miss["reason"].as_str().unwrap_or("")));
    }
    if result["truncated"] == true { lines.push("Some search results were truncated.".into()); }
    tool_ok(lines.join("\n"), Some(result))
}

/// Caller-supplied text echoed into a message is cut, so a huge id cannot make a huge reply.
fn shown(text: &str) -> String {
    let head: String = text.chars().take(128).collect();
    if head.len() < text.len() { format!("{head}...") } else { head }
}

/// Resolve `muya.<tool>` to a catalog entry, or the typed error result.
fn resolve(id: &str) -> Result<&'static CatalogEntry, Value> {
    if let Some(ToolId::Muya(tool @ ("run_tool" | "search_tools" | "describe_tool"))) = parse_id(id) {
        return Err(gw_error("call_directly", format!("'{tool}' is a tool of its own. Call it directly by name, not through run_tool."),
            "Its input schema is in your tool list.", vec![]));
    }
    let entries = &catalog().0;
    let not_found = |given: &str| {
        if let Some(why) = muya_tool_catalog::closed(given) {
            return gw_error("not_available", format!("The tool '{}' exists but is closed now.", shown(id)), why, vec![]);
        }
        let near = suggestions(given, entries);
        gw_error(
            "not_found",
            format!("No tool with id '{}'. Nearest ids: {}", shown(id), near.join(", ")),
            "Find an id with search_tools; ids look like muya.<tool>. A tool that came to Muya after this session began is missing here until the session is updated: ask the user to press Update on its tab, or to start a new session.",
            vec![("suggestions", json!(near))],
        )
    };
    match parse_id(id) {
        None => Err(not_found(id)),
        Some(ToolId::Server(server, _) | ToolId::Inner(server, _)) => Err(gw_error(
            "server_unavailable",
            format!("Server '{}' is not available.", shown(server)),
            "Only the server 'muya' exists here; its tool ids look like muya.<tool>.",
            vec![],
        )),
        Some(ToolId::Muya(tool)) => entries.iter().find(|e| e.name == tool).ok_or_else(|| not_found(tool)),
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
        let wait = if matches!(parse_id(&id), Some(ToolId::Inner(..))) { RUN_WAIT } else { Duration::from_secs(2) };
        if let Some(mut reply) = downstream_call(json!({"op":"gw.describe","id":id}), wait) {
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
        return transport_error();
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
        return Ok(super::render_tool_result("run_tool", transport_error()));
    }
    if valid_inner_id(&id) && matches!(parse_id(&id), Some(ToolId::Server(..)) | None) {
        let prefix = id.split_once('.').map(|(server, _)| server);
        if prefix.is_some_and(|server| with_catalog(|_, _, servers, _| servers.iter().any(|n| n == server))) {
            return Ok(super::render_tool_result("run_tool", invalid_arguments("Invalid tool id.".into(), "Use the exact id returned by search_tools.", vec![])));
        }
        return Ok(super::render_tool_result("run_tool", gw_error("server_unavailable",
            "Use the id exactly as search_tools gave it, \"<server>::<id>\" for an inner tool.".into(),
            "Search for the tool first.", vec![])));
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
            kind.clone().unwrap_or_else(|| "ok".into())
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
                    if let Some(id) = note["id"].as_str() {
                        record["id"] = json!(id);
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
) -> bool {
    let written = super::write_line(out, reply);
    if let Some(r) = record() {
        offer(r);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;

    #[test]
    fn resolving_a_meta_tool_tells_the_agent_to_call_it_directly() {
        for tool in ["run_tool", "search_tools", "describe_tool"] {
            let Err(reply) = resolve(&format!("muya.{tool}")) else { panic!("a meta tool is not a catalog target") };
            let error = &reply["structuredContent"]["error"];
            assert_eq!(error["kind"], "call_directly");
            assert!(error["message"].as_str().unwrap().contains(tool));
            assert!(error.get("suggestions").is_none());
        }
    }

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
    fn nested_merge_reserves_places_by_server_and_uses_local_first_on_rank_ties() {
        let local = |server: &str, name: &str| CatalogEntry {
            id: format!("{server}.{name}"), server: server.into(), name: name.into(), description: "Local".into(),
            input_schema: json!({}), read_only: false, destructive: None, group: "downstream".into(),
        };
        let a = local("a", "local_one");
        let b = local("a", "local_two");
        let inside = json!({"source":"upstream", "missing":[{"server":"down","reason":"no answer"}], "hits":[
            {"server":"a","id":"a::inner_one"}, {"server":"z","id":"z::inner_one"}, {"server":"z","id":"z::inner_two"}
        ]});
        let merged = merge(vec![&a, &b], inside.clone(), 3);
        let ids: Vec<_> = merged["hits"].as_array().unwrap().iter().map(|h| h["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["a.local_one", "z::inner_one", "a::inner_one"]);
        let merged = merge(vec![&a, &b], inside, 1);
        assert_eq!(merged["missing"], json!([{"server":"down","reason":"no answer"}, {"server":"z","reason":"left out for room"}]));
        assert_eq!(merged["truncated"], true);
    }

    #[test]
    fn nested_merge_drops_schemas_before_places_in_both_formats() {
        for format in ["json", "toon"] {
            let hits: Vec<_> = (0..10).map(|i| json!({"server":format!("server{i}"), "id":format!("server{i}::tool"),
                "description":"x".repeat(1000), "inputSchema":{"example":"\"".repeat(8190)}})).collect();
            // In JSON mode the compact data fits; in TOON the additional string escaping needs trimming.
            let mut inside = json!({"source":"upstream", "hits":hits,"missing":[]});
            if format == "json" {
                // Force the JSON budget case by doubling each schema cell.
                for hit in inside["hits"].as_array_mut().unwrap() {
                    hit["inputSchema"]["second"] = json!("x".repeat(10000));
                }
            }
            let legacy = format == "json";
            let merged = merge(vec![], inside, 10);
            let reply = bounded_search(merged, None, legacy);
            let rendered = super::super::text_output::render_result("search_tools", reply.clone(), false, legacy);
            let merged = &reply["structuredContent"];
            assert!(rendered.to_string().len() < 256 * 1024);
            assert_eq!(merged["hits"].as_array().unwrap().len(), 10);
            assert_eq!(merged["truncated"], true);
            assert!(merged["hits"].as_array().unwrap().iter().any(|h| h.get("inputSchema").is_none()));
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
