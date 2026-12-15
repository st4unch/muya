//! MCP success text. TOON 4.4 table syntax for flat rows, with JSON for other shapes.
//! The sidecar formats only values already selected and scrubbed by the tool handler.

use std::fmt::Write;

use serde_json::Value;

pub(crate) fn legacy() -> bool {
    std::env::var_os("MUYA_MCP_TEXT_FORMAT").is_some_and(|value| value == "json")
}

pub(crate) fn data(value: &Value) -> String {
    if legacy() {
        return serde_json::to_string_pretty(value).expect("serialize JSON value");
    }
    if let Some(rows) = value.as_array() {
        return list("", rows).unwrap_or_else(|| value.to_string());
    }
    table_object(value).unwrap_or_else(|| value.to_string())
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
