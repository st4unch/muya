//! Edits a single member of an already validated JSON config without rewriting
//! the formatting or values of unrelated members.

use std::ops::Range;

use serde_json::Value;

struct Member {
    key: String,
    start: usize,
    value: Range<usize>,
    comma: Option<usize>,
}

fn space(bytes: &[u8], mut cursor: usize) -> usize {
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    cursor
}

fn string_end(bytes: &[u8], mut cursor: usize) -> Option<usize> {
    if bytes.get(cursor) != Some(&b'"') {
        return None;
    }
    cursor += 1;
    while let Some(value) = bytes.get(cursor) {
        match value {
            b'"' => return Some(cursor + 1),
            b'\\' => cursor += 2,
            _ => cursor += 1,
        }
    }
    None
}

fn value_end(bytes: &[u8], mut cursor: usize) -> Option<usize> {
    match bytes.get(cursor)? {
        b'"' => string_end(bytes, cursor),
        b'{' | b'[' => {
            let mut depth = 1;
            cursor += 1;
            while let Some(value) = bytes.get(cursor) {
                match value {
                    b'"' => {
                        cursor = string_end(bytes, cursor)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(cursor + 1);
                        }
                    }
                    _ => {}
                }
                cursor += 1;
            }
            None
        }
        _ => {
            while bytes
                .get(cursor)
                .is_some_and(|v| !v.is_ascii_whitespace() && !matches!(v, b',' | b'}' | b']'))
            {
                cursor += 1;
            }
            Some(cursor)
        }
    }
}

fn members(bytes: &[u8], opening: usize) -> Option<Vec<Member>> {
    if bytes.get(opening) != Some(&b'{') {
        return None;
    }
    let mut cursor = space(bytes, opening + 1);
    let mut rows: Vec<Member> = Vec::new();
    while bytes.get(cursor) != Some(&b'}') {
        let start = cursor;
        let end = string_end(bytes, cursor)?;
        let key: String = serde_json::from_slice(&bytes[start..end]).ok()?;
        if rows.iter().any(|row| row.key == key) {
            return None;
        }
        cursor = space(bytes, end);
        if bytes.get(cursor) != Some(&b':') {
            return None;
        }
        let start_value = space(bytes, cursor + 1);
        let end_value = value_end(bytes, start_value)?;
        cursor = space(bytes, end_value);
        let comma = (bytes.get(cursor) == Some(&b',')).then_some(cursor);
        rows.push(Member {
            key,
            start,
            value: start_value..end_value,
            comma,
        });
        if comma.is_some() {
            cursor = space(bytes, cursor + 1);
        }
    }
    Some(rows)
}

pub(super) fn edit(
    text: &str,
    path: &[&str],
    replacement: Option<&Value>,
) -> Result<String, String> {
    serde_json::from_str::<Value>(text).map_err(|_| "Invalid JSON client config.")?;
    let bytes = text.as_bytes();
    let mut opening = space(bytes, 0);
    for (index, component) in path.iter().enumerate() {
        let entries = members(bytes, opening)
            .ok_or("Expected an object with distinct keys in the client config.")?;
        let found = entries.iter().position(|entry| &entry.key == component);
        let last = index + 1 == path.len();

        if let Some(found) = found {
            let entry = &entries[found];
            if !last {
                opening = entry.value.start;
                continue;
            }
            let mut output = text.to_owned();
            match replacement {
                Some(value) => output.replace_range(entry.value.clone(), &value.to_string()),
                None if entry.comma.is_some() => {
                    output
                        .replace_range(entry.start..entry.comma.unwrap_or(entry.value.end) + 1, "");
                }
                None if found > 0 => {
                    let start = entries[found - 1]
                        .comma
                        .ok_or("Missing JSON member separator.")?;
                    output.replace_range(start..entry.value.end, "");
                }
                None => output.replace_range(entry.start..entry.value.end, ""),
            }
            return Ok(output);
        }

        let Some(value) = replacement else {
            return Ok(text.to_owned());
        };
        let mut value = value.clone();
        for key in path[index + 1..].iter().rev() {
            let mut object = serde_json::Map::new();
            object.insert((*key).into(), value);
            value = Value::Object(object);
        }
        let key = serde_json::to_string(component).map_err(|_| "Invalid client config key.")?;
        let mut output = text.to_owned();
        let (at, comma) = entries
            .last()
            .map_or((opening + 1, ""), |entry| (entry.value.end, ","));
        output.insert_str(at, &format!("{comma}\n  {key}: {value}"));
        return Ok(output);
    }
    Err("No client config member selected.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_and_readding_one_member_preserves_unrelated_bytes() {
        let original = "{\n \"model\" : [1,  2],\n \"mcp\" : { \"other\": { \"x\":0 }, \"one\": { \"url\": \"x}[]\" } },\n \"settings\":  true \n}";
        let removed = edit(original, &["mcp", "one"], None).unwrap();
        let restored = edit(
            &removed,
            &["mcp", "one"],
            Some(&serde_json::json!({"type":"local"})),
        )
        .unwrap();
        for value in [removed, restored] {
            assert!(value.contains("\"model\" : [1,  2]"));
            assert!(value.contains("\"other\": { \"x\":0 }"));
            assert!(value.contains("\"settings\":  true"));
            serde_json::from_str::<Value>(&value).unwrap();
        }
    }
}
// The hook installer edits a single array without reserializing its other
// entries. Offsets refer to UTF-8 input; JSON punctuation is always ASCII.

pub(super) enum ElementEdit {
    Keep,
    Remove,
    Replace(String),
}

struct Element {
    value: Range<usize>,
    comma: Option<usize>,
}

fn array_elements(bytes: &[u8], start: usize) -> Option<Vec<Element>> {
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut cursor = space(bytes, start + 1);
    let mut elements = Vec::new();
    while bytes.get(cursor) != Some(&b']') {
        let begin = cursor;
        let end = value_end(bytes, begin)?;
        cursor = space(bytes, end);
        let comma = (bytes.get(cursor) == Some(&b',')).then_some(cursor);
        elements.push(Element {
            value: begin..end,
            comma,
        });
        if comma.is_some() {
            cursor = space(bytes, cursor + 1);
        }
    }
    Some(elements)
}

fn at_path(bytes: &[u8], path: &[&str]) -> Result<Option<usize>, String> {
    let mut opening = space(bytes, 0);
    for key in path {
        let fields = members(bytes, opening)
            .ok_or("Expected an object with distinct hook configuration keys.")?;
        let Some(member) = fields.iter().find(|member| member.key == *key) else {
            return Ok(None);
        };
        opening = member.value.start;
    }
    Ok(Some(opening))
}

pub(super) fn bool_at(text: &str, path: &[&str]) -> Result<Option<bool>, String> {
    let Some(start) = at_path(text.as_bytes(), path)? else {
        return Ok(None);
    };
    let end = value_end(text.as_bytes(), start).ok_or("Expected a JSON value.")?;
    Ok(match &text[start..end] {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    })
}

pub(super) fn edit_elements(
    text: &str,
    path: &[&str],
    mutate: impl Fn(&str) -> Result<ElementEdit, String>,
) -> Result<String, String> {
    serde_json::from_str::<Value>(text).map_err(|_| "Invalid hook configuration.")?;
    let Some(start) = at_path(text.as_bytes(), path)? else {
        return Ok(text.to_owned());
    };
    let elements = array_elements(text.as_bytes(), start).ok_or("Expected a hook array.")?;
    let changes: Vec<_> = elements
        .iter()
        .map(|element| mutate(&text[element.value.clone()]))
        .collect::<Result<_, _>>()?;
    let mut edits = Vec::new();
    let mut index = 0;
    while index < changes.len() {
        match &changes[index] {
            ElementEdit::Keep => index += 1,
            ElementEdit::Replace(replacement) => {
                edits.push((elements[index].value.clone(), replacement.as_str()));
                index += 1;
            }
            ElementEdit::Remove => {
                let first = index;
                while matches!(changes.get(index), Some(ElementEdit::Remove)) {
                    index += 1;
                }
                let last = &elements[index - 1];
                let range = if let Some(comma) = last.comma {
                    elements[first].value.start..comma + 1
                } else if first > 0 {
                    let comma = elements[first - 1].comma.ok_or("Missing hook separator.")?;
                    comma..last.value.end
                } else {
                    elements[first].value.start..last.value.end
                };
                edits.push((range, ""));
            }
        }
    }
    let mut output = text.to_owned();
    for (range, replacement) in edits.into_iter().rev() {
        output.replace_range(range, replacement);
    }
    Ok(output)
}

pub(super) fn push_element(text: &str, path: &[&str], value: &Value) -> Result<String, String> {
    serde_json::from_str::<Value>(text).map_err(|_| "Invalid hook configuration.")?;
    let Some(start) = at_path(text.as_bytes(), path)? else {
        return edit(text, path, Some(&serde_json::json!([value])));
    };
    let elements = array_elements(text.as_bytes(), start).ok_or("Expected a hook array.")?;
    let (at, comma) = elements
        .last()
        .map_or((start + 1, ""), |last| (last.value.end, ","));
    let mut result = text.to_owned();
    result.insert_str(at, &format!("{comma}{value}"));
    Ok(result)
}

#[cfg(test)]
mod hook_tests {
    use super::*;
    #[test]
    fn tagged_hooks_can_be_added_and_removed_byte_for_byte() {
        let existing = "{ \"hooks\" : { \"PostToolUse\" : [ { \"matcher\" : \"custom\", \"hooks\": [] } ] }, \"x\": 0 }";
        let path = ["hooks", "PostToolUse"];
        let tagged = serde_json::json!({"matcher":"mcp__.*","tag":true});
        let installed = push_element(existing, &path, &tagged).unwrap();
        let removed = edit_elements(&installed, &path, |raw| {
            let value: Value = serde_json::from_str(raw).unwrap();
            Ok(if value["tag"] == true {
                ElementEdit::Remove
            } else {
                ElementEdit::Keep
            })
        })
        .unwrap();
        assert_eq!(removed, existing);
    }
}
