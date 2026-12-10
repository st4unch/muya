//! The gateway layer of the sidecar (PRD docs/prd-mcp-gateway.md): the three meta-tools `search_tools`,
//! `describe_tool` and `run_tool`, and the tool-mode filter of `tools/list`. Nothing here opens a socket except
//! through `handle_tools_call`, which `run_tool` calls for the target exactly as a direct call would.

use std::sync::OnceLock;
use std::time::Instant;

use muya_tool_catalog::{clip_query, digest, entries, split_id, suggestions, CatalogEntry, Index, SERVER};
use serde_json::{json, Map, Value};

use super::{handle_tools_call, reject_unknown_args, tool_ok};

/// The tools `compact` mode lists, in this order (D36).
const COMPACT_TOOLS: [&str; 7] = ["search_tools", "describe_tool", "run_tool", "list_sessions", "send_to_session", "bridge_send", "usage"];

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
    ]
}

/// The full static list: the 45 catalog tools, then the three meta-tools. The version hash covers this list.
pub fn full_tools_list() -> Value {
    let mut list = muya_tool_catalog::muya_tools_json();
    if let Some(tools) = list["tools"].as_array_mut() {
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
    let Ok(home) = std::env::var("HOME") else { return false };
    let path = std::path::Path::new(&home).join(".claude/muya-app.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v.get("mcpToolMode").and_then(Value::as_str) == Some("compact"))
}

/// What `tools/list` answers: the full list, or the seven tools of `compact` mode. Only the listing is
/// filtered; `tools/call` dispatches every tool in both modes.
pub fn listed_tools() -> Value {
    let full = full_tools_list();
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

fn catalog() -> &'static [CatalogEntry] {
    static ENTRIES: OnceLock<Vec<CatalogEntry>> = OnceLock::new();
    ENTRIES.get_or_init(entries)
}

/// Built on the first search, never at startup.
fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| Index::new(catalog()))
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
    let entries = catalog();
    let hits: Vec<&CatalogEntry> = index().search(&clip_query(query), limit).into_iter().map(|i| &entries[i]).collect();
    if hits.is_empty() {
        return tool_ok("No matching tools.".into(), Some(json!({ "hits": [] })));
    }
    let text: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(n, e)| {
            let flags = if e.read_only {
                " [read-only]"
            } else if e.destructive == Some(true) {
                " [destructive]"
            } else {
                ""
            };
            let cut = e.description.chars().count() > 120;
            let desc: String = e.description.chars().take(120).collect();
            format!("{}. {}{flags} - {desc}{}", n + 1, e.id, if cut { "..." } else { "" })
        })
        .collect();
    let hits_json: Vec<Value> = hits.iter().enumerate().map(|(n, e)| e.to_json(n < 3)).collect();
    tool_ok(text.join("\n"), Some(json!({ "hits": hits_json })))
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

fn describe_tool(args: &Value) -> Value {
    let id = match id_arg("describe_tool", args) {
        Ok(id) => id,
        Err(e) => return e,
    };
    match resolve(&id) {
        Ok(e) => {
            let text = format!("{} - {}", e.id, e.description);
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
        Err(e) => return Ok(e),
    };
    let entry = match resolve(&id) {
        Ok(e) => e,
        Err(e) => return Ok(e),
    };
    // A value that is not an object is handed over as it is, which is what a direct call does with it.
    let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if let Err(message) = reject_unknown_args(&entry.name, &arguments) {
        return Ok(invalid_arguments(
            message,
            "Remove the argument, or check the schema in error.schema.",
            vec![("schema", entry.input_schema.clone())],
        ));
    }
    handle_tools_call(&json!({ "name": entry.name, "arguments": arguments }))
}

/// The arm of `handle_tools_call` for the three meta-tools; `None` for any other name.
pub fn call_meta(name: &str, args: &Value) -> Option<Result<Value, (i64, String)>> {
    match name {
        "search_tools" => Some(Ok(search_tools(args))),
        "describe_tool" => Some(Ok(describe_tool(args))),
        "run_tool" => Some(run_tool(args)),
        _ => None,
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
fn error_kind(result: &Value) -> Option<String> {
    (result["isError"] == true)
        .then(|| result["structuredContent"]["error"]["kind"].as_str().map(str::to_string))
        .flatten()
}

/// The record for one `tools/call` of a meta-tool, built after the reply has gone out. `None` for any other tool:
/// direct calls are not audited. Values never enter it; see `muya-core`'s sanitizer for the broker's half.
pub fn audit_record(name: &str, args: &Value, result: &Result<Value, (i64, String)>, started: Instant) -> Option<Value> {
    let top_declared: &[&str] = match name {
        "search_tools" => &["query", "limit"],
        "describe_tool" => &["id"],
        "run_tool" => &["id", "arguments"],
        _ => return None,
    };
    let top = args.as_object();
    let extra = top.map_or(0, |m| m.keys().filter(|k| !top_declared.contains(&k.as_str())).count());
    let mut id = String::new();
    let mut summary = json!({});
    let mut unknown = 0usize;
    let mut mismatch: Vec<String> = Vec::new();
    let reply = result.as_ref().ok();
    let kind = reply.and_then(error_kind);
    let outcome: String = match name {
        "search_tools" => {
            summary = summarize(top, top_declared);
            if kind.is_some() { "invalid_arguments".into() } else { "ok".into() }
        }
        "describe_tool" => {
            summary = summarize(top, top_declared);
            match kind {
                Some(k) => k,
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
                    kind.unwrap_or_else(|| "invalid_arguments".into())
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
    Some(json!({
        "op": "gw.record",
        "id": id,
        "via": name,
        "client": super::audit::client(),
        "outcome": outcome,
        "durationMs": started.elapsed().as_millis() as u64,
        "argsSummary": summary,
        "unknownArgCount": unknown + extra,
        "schemaMismatch": mismatch,
    }))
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
