//! The gateway layer of the sidecar (PRD docs/prd-mcp-gateway.md): the three meta-tools `search_tools`,
//! `describe_tool` and `run_tool`, and the tool-mode filter of `tools/list`. Nothing here opens a socket except
//! through `handle_tools_call`, which `run_tool` calls for the target exactly as a direct call would.

use std::sync::OnceLock;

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
/// means `full` (D8, D38).
fn compact_mode() -> bool {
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
