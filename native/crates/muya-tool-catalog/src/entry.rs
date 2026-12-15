//! Catalog entries: `muya.<tool>` ids, the id rule, suggestions for an unknown id, and the static digest.

use serde_json::{json, Map, Value};

use crate::meta::{GROUPS, MUYA_TOOL_META, NATIVE_TOOL_META};
use crate::muya_tools::muya_tools_json;
use crate::native_tools::native_tools_json;

/// The server name of every entry this crate builds.
pub const SERVER: &str = "muya";

/// One tool as the gateway shows it. Later sources of tools join through this same shape (D30).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct CatalogEntry {
    pub id: String,
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub read_only: bool,
    /// `None` when unknown (AC-14).
    pub destructive: Option<bool>,
    pub group: String,
}

impl CatalogEntry {
    /// The wire object of a hit or of `describe_tool`: `readOnly` only when true, `destructive` unless unknown.
    pub fn to_json(&self, with_schema: bool) -> Value {
        let mut o = Map::new();
        o.insert("id".into(), json!(self.id));
        o.insert("server".into(), json!(self.server));
        o.insert("name".into(), json!(self.name));
        o.insert("description".into(), json!(self.description));
        if self.read_only {
            o.insert("readOnly".into(), json!(true));
        }
        if let Some(d) = self.destructive {
            o.insert("destructive".into(), json!(d));
        }
        o.insert("group".into(), json!(self.group));
        if with_schema {
            o.insert("inputSchema".into(), self.input_schema.clone());
        }
        Value::Object(o)
    }
}

/// The 48 entries (the 45 classic tools, then the Muya 5 ones), in catalog order.
pub fn entries() -> Vec<CatalogEntry> {
    let (classic, native) = (muya_tools_json(), native_tools_json());
    let tools = [&classic, &native].into_iter().flat_map(|l| l["tools"].as_array().into_iter().flatten());
    tools
        .map(|t| {
            let name = t["name"].as_str().unwrap_or_default().to_string();
            let meta = MUYA_TOOL_META.iter().chain(NATIVE_TOOL_META.iter()).find(|m| m.name == name);
            CatalogEntry {
                id: format!("{SERVER}.{name}"),
                server: SERVER.to_string(),
                description: t["description"].as_str().unwrap_or_default().to_string(),
                input_schema: t["inputSchema"].clone(),
                read_only: meta.is_some_and(|m| m.read_only),
                destructive: meta.and_then(|m| m.destructive),
                group: meta.map(|m| m.group).unwrap_or("misc").to_string(),
                name,
            }
        })
        .collect()
}

/// Split `<server>.<tool>` at the first `.` (D30); `None` when there is no `.`.
pub fn split_id(id: &str) -> Option<(&str, &str)> {
    id.split_once('.')
}

/// Levenshtein distance over chars.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The three entry ids whose tool name is nearest to `given` (the tool part of the id, or the whole text when
/// it has no prefix); ties keep catalog order. Always `min(3, entries)` ids.
pub fn suggestions(given: &str, entries: &[CatalogEntry]) -> Vec<String> {
    let mut ranked: Vec<(usize, &CatalogEntry)> = entries.iter().map(|e| (distance(given, &e.name), e)).collect();
    ranked.sort_by_key(|(d, _)| *d); // stable: ties stay in catalog order
    ranked.into_iter().take(3).map(|(_, e)| e.id.clone()).collect()
}

/// The static digest that ends the `search_tools` description: server, tool count, every group with its count.
/// Built from the metadata table alone, so it is the same on every build and never depends on the broker.
pub fn digest() -> String {
    let groups: Vec<String> = GROUPS
        .iter()
        .map(|(g, what)| format!("{g} {} ({what})", MUYA_TOOL_META.iter().chain(NATIVE_TOOL_META.iter()).filter(|m| m.group == *g).count()))
        .collect();
    format!("server muya, {} tools: {}.", MUYA_TOOL_META.len() + NATIVE_TOOL_META.len(), groups.join("; "))
}
