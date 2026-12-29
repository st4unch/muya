//! MCP success text. TOON 4.4 table syntax for flat rows, with JSON for other shapes.
//! The sidecar formats only values already selected and scrubbed by the tool handler.

use std::{cell::Cell, fmt::Write};

use muya_tool_catalog::ReplyFormat;

use serde_json::{json, Value};

thread_local! {
    // Direct dispatch, run_tool and the renderer share one snapshot per stdio request.
    static FORMAT: Cell<ReplyFormat> = const { Cell::new(ReplyFormat::Toon) };
}

fn resolve_format(env: Option<&str>, saved: Option<&str>) -> ReplyFormat {
    env.and_then(ReplyFormat::parse)
        .or_else(|| saved.and_then(ReplyFormat::parse))
        .unwrap_or_default()
}

pub(crate) fn begin_call() {
    let env = std::env::var("MUYA_MCP_TEXT_FORMAT").ok();
    let prefs = super::gateway::prefs();
    let saved = prefs.as_ref().and_then(|prefs| prefs["mcpReplyFormat"].as_str());
    FORMAT.set(resolve_format(env.as_deref(), saved));
}

pub(crate) fn with_env_override(saved: ReplyFormat) -> ReplyFormat {
    std::env::var("MUYA_MCP_TEXT_FORMAT")
        .ok()
        .and_then(|value| ReplyFormat::parse(&value))
        .unwrap_or(saved)
}

pub(crate) fn legacy() -> bool {
    FORMAT.get() == ReplyFormat::Json
}

#[cfg(test)]
#[test]
fn reply_format_prefers_env_then_saved_then_toon() {
    use ReplyFormat::{Json, Toon};
    assert_eq!(resolve_format(Some("json"), Some("toon")), Json);
    assert_eq!(resolve_format(Some("toon"), Some("json")), Toon);
    assert_eq!(resolve_format(Some("invalid"), Some("json")), Json);
    assert_eq!(resolve_format(None, Some("json")), Json);
    assert_eq!(resolve_format(None, Some("invalid")), Toon);
    assert_eq!(resolve_format(None, None), Toon);
}

pub(crate) fn data(value: &Value) -> String {
    if legacy() {
        return serde_json::to_string_pretty(value).expect("serialize JSON value");
    }
    encode(value)
}

fn encode(value: &Value) -> String {
    if let Some(rows) = value.as_array() {
        return list("", rows).unwrap_or_else(|| value.to_string());
    }
    table_object(value).unwrap_or_else(|| value.to_string())
}

/// Convert only Muya-authored results. Dispatch leaves upstream-owned MCP results on their own path.
pub(crate) fn render_result(
    name: &str,
    mut result: Value,
    has_output_schema: bool,
    legacy: bool,
) -> Value {
    if has_output_schema || legacy {
        return result;
    }
    let Some(result_fields) = result.as_object_mut() else {
        return result;
    };
    let Some(mut data) = result_fields.shift_remove("structuredContent") else {
        return result;
    };
    let is_error = result_fields.get("isError") == Some(&Value::Bool(true));
    let contents = result_fields
        .get_mut("content")
        .and_then(Value::as_array_mut)
        .expect("Muya tool results have a content array");

    if is_error {
        contents.push(text_block(data.to_string()));
        return result;
    }

    if name == "list_sessions"
        && data["sessions"].as_array().is_some_and(|sessions| {
            sessions
                .iter()
                .any(|session| session["waitingFor"].is_string())
        })
    {
        data["waitingHint"] =
            json!("Use send_to_session with deliver:\"keys\" to answer a permission prompt.");
    }
    let text = if name == "schedules_list" {
        encode_schedules(&data)
    } else if name == "search_tools" && data["source"].is_string() {
        nested_search(&data)
    } else if matches!(name, "search_tools" | "mcp_list_servers") {
        // Agent, operator, local and remote server rows deliberately expose different fields.
        data.to_string()
    } else {
        encode(&data)
    };
    let block = text_block(text);
    // These replies give the caller instructions which cannot be recovered from the data fields.
    let guidance = name.starts_with("bridge_")
        || matches!(
            name,
            "ssh_open"
                | "ssh_session_open"
                | "open_session"
                | "open_terminal"
                | "send_to_session"
                | "compact_session"
                | "ssh_add_server"
                | "add_secret"
                | "update_secret"
                | "model_provider_propose"
                | "muya_agent"
        )
        || (name == "ssh_session_exec" && data["timedOut"] == true)
        || (matches!(name, "mcp_add_server" | "mcp_update_server")
            && data["server"]["pendingApproval"] == true);
    if guidance {
        contents.insert(0, block);
    } else {
        contents.clear();
        contents.push(block);
    }
    result
}

fn text_block(text: String) -> Value {
    json!({ "type": "text", "text": text })
}

/// Carry schemas as JSON cells in the TOON table so argument names remain visible to the model.
pub(crate) fn nested_search(data: &Value) -> String {
    let mut table = data.clone();
    if let Some(hits) = table["hits"].as_array_mut() {
        for hit in hits {
            if let Some(schema) = hit.as_object_mut().and_then(|o| o.get_mut("inputSchema")) {
                *schema = json!(schema.to_string());
            }
        }
    }
    table_object(&table).unwrap_or_else(|| data.to_string())
}

/// Schedule types have different fields, some with arrays. Carry nested cells as compact
/// JSON strings and name those columns so the original objects can be reconstructed.
fn encode_schedules(value: &Value) -> String {
    let compact = value.to_string();
    let Some(rows) = value["jobs"].as_array() else {
        return compact;
    };
    let mut fields = std::collections::BTreeMap::<&str, (usize, bool)>::new();
    for row in rows {
        let Some(row) = row.as_object() else {
            return compact;
        };
        for (key, cell) in row {
            let (count, nested) = fields.entry(key).or_default();
            *count += 1;
            *nested |= cell.is_object() || cell.is_array();
        }
    }
    let columns: Vec<_> = fields
        .into_iter()
        .filter_map(|(key, (count, nested))| (nested || count < rows.len()).then_some(key))
        .collect();
    if columns.is_empty() {
        return encode(value);
    }
    if columns.iter().any(|column| column.contains(',')) || value.get("jobsJsonColumns").is_some() {
        return compact;
    }
    let mut table = value.clone();
    table["jobsJsonColumns"] = json!(columns.join(","));
    for row in table["jobs"].as_array_mut().unwrap() {
        let row = row.as_object_mut().unwrap();
        for key in &columns {
            if let Some(cell) = row.get_mut(*key) {
                if !cell.is_null() {
                    *cell = json!(cell.to_string());
                }
            } else {
                // No JSON serialization is empty. Distinguish an absent field from a null cell.
                row.insert((*key).into(), json!(""));
            }
        }
    }
    match table_object(&table) {
        Some(text) if text.len() < compact.len() => text,
        _ => compact,
    }
}

/// An object with only scalar fields and one or more flat lists, such as schedule history.
fn table_object(value: &Value) -> Option<String> {
    let fields = value.as_object()?;
    if !fields.values().any(Value::is_array) {
        return None;
    }
    let mut output = String::new();
    for (name, value) in fields {
        if !output.is_empty() {
            output.push('\n');
        }
        if let Some(rows) = value.as_array() {
            map_key(&mut output, name);
            write_table(&mut output, rows)?;
        } else {
            map_key(&mut output, name);
            output.push_str(": ");
            scalar(&mut output, value)?;
        }
    }
    Some(output)
}

pub(crate) fn list(name: &str, rows: &[Value]) -> Option<String> {
    let mut output = String::from(name);
    write_table(&mut output, rows)?;
    Some(output)
}

fn write_table(output: &mut String, rows: &[Value]) -> Option<()> {
    let mut columns = Vec::new();
    for row in rows {
        let row = row.as_object().filter(|row| !row.is_empty())?;
        for key in row.keys() {
            if !columns.contains(&key.as_str()) {
                columns.push(key.as_str());
            }
        }
    }
    if rows.is_empty() {
        output.push_str(if output.is_empty() { "[]" } else { ": []" });
        return Some(());
    }
    write!(output, "[{}]", rows.len()).unwrap();
    output.push('{');
    for (i, key) in columns.iter().enumerate() {
        if i > 0 {
            output.push(',');
        }
        map_key(output, key);
    }
    output.push_str("}:");
    for row in rows {
        output.push_str("\n  ");
        for (i, key) in columns.iter().enumerate() {
            if i > 0 {
                output.push(',');
            }
            scalar(output, &row[*key])?;
        }
    }
    Some(())
}

fn map_key(output: &mut String, key: &str) {
    let mut bytes = key.bytes();
    if bytes
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
    {
        output.push_str(key);
    } else {
        quoted(output, key);
    }
}

fn scalar(output: &mut String, value: &Value) -> Option<()> {
    match value {
        Value::String(s) if needs_quotes(s) => quoted(output, s),
        Value::String(s) => output.push_str(s),
        Value::Number(n) if n.is_f64() => {
            let number = n.as_f64()?;
            write!(output, "{}", if number == 0.0 { 0.0 } else { number }).unwrap();
        }
        Value::Array(_) | Value::Object(_) => return None,
        v => write!(output, "{v}").unwrap(),
    }
    Some(())
}

fn needs_quotes(s: &str) -> bool {
    s.is_empty()
        || s.starts_with([' ', '\t', '-', '#'])
        || s.ends_with([' ', '\t'])
        || matches!(s, "true" | "false" | "null")
        || numeric_like(s)
        || s.bytes().any(|c| {
            matches!(
                c,
                0..=31 | b',' | b':' | b'"' | b'\\' | b'[' | b']' | b'{' | b'}'
            )
        })
}

fn numeric_like(s: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit());
    let mantissa = match s.split_once(['e', 'E']) {
        Some((mantissa, exponent))
            if digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)) =>
        {
            mantissa
        }
        Some(_) => return false,
        None => s,
    };
    let mantissa = mantissa.strip_prefix('+').unwrap_or(mantissa);
    match mantissa.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(mantissa),
    }
}

fn quoted(output: &mut String, s: &str) {
    output.push('"');
    for c in s.chars() {
        match c {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\0'..='\u{1f}' => write!(output, "\\u{:04x}", u32::from(c)).unwrap(),
            c => output.push(c),
        }
    }
    output.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn typed_and_legacy_results_keep_their_original_envelope() {
        let original = json!({
            "content": [{"type":"text","text":"Legacy text"}],
            "structuredContent": {"field": "value"},
            "isError": false,
        });
        assert_eq!(render_result("a", original.clone(), true, false), original);
        assert_eq!(render_result("a", original.clone(), false, true), original);
        let compact = render_result("a", original, false, false);
        assert!(compact.get("structuredContent").is_none());
        assert_eq!(compact["content"][0]["text"], r#"{"field":"value"}"#);
    }

    #[test]
    fn flat_rows_pad_missing_fields_and_preserve_scalars() {
        let rows = json!([
            {"name": "alpha", "count": 7, "ready": true},
            {"name": "0042", "region": "east", "ready": false},
        ]);
        assert_eq!(
            list("items", rows.as_array().unwrap()).unwrap(),
            "items[2]{name,count,ready,region}:\n  alpha,7,true,null\n  \"0042\",null,false,east"
        );
        assert_eq!(list("items", &[]).unwrap(), "items: []");
        assert!(list("items", &[json!({"nested": {}})]).is_none());
    }

    #[test]
    fn scalar_quoting_keeps_data_on_one_row() {
        let rows = [json!({
            "label, display": "# build:\nname, \"quoted\" \\ path\t",
            "nullAsText": "null",
            "exponentAsText": "+1e-6",
            "controls": "\u{8}\u{c}\r",
            "space": "  Türkçe ",
            "small": 0.000000001,
        })];
        assert_eq!(
            list("", &rows).unwrap(),
            "[1]{\"label, display\",nullAsText,exponentAsText,controls,space,small}:\n  \"# build:\\nname, \\\"quoted\\\" \\\\ path\\t\",\"null\",\"+1e-6\",\"\\u0008\\u000c\\r\",\"  Türkçe \",0.000000001"
        );
    }
}
