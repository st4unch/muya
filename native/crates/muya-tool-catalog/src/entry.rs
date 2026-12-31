//! Catalog entries: `muya.<tool>` ids, the id rule, suggestions for an unknown id, and the static digest.

use serde_json::{json, Map, Value};

use crate::{native_tool_meta, pack, GROUPS, MUYA_TOOL_META};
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

/// Every entry (the 45 classic tools, then the Muya 5 ones), in catalog order.
pub fn entries() -> Vec<CatalogEntry> {
    let (classic, native) = (muya_tools_json(), native_tools_json());
    let metas: Vec<_> = MUYA_TOOL_META.iter().chain(native_tool_meta()).collect();
    let tools = [&classic, &native].into_iter().flat_map(|l| l["tools"].as_array().into_iter().flatten());
    tools
        .map(|t| {
            let name = t["name"].as_str().unwrap_or_default().to_string();
            let meta = metas.iter().find(|m| m.name == name);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolId<'a> {
    Muya(&'a str),
    Server(&'a str, &'a str),
    Inner(&'a str, &'a str),
}

pub fn valid_inner_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b))
}

/// The first `::` is the only inner separator, even if the inner id contains dots or colons.
pub fn parse_id(id: &str) -> Option<ToolId<'_>> {
    let server_ok = |s: &str| (1..=64).contains(&s.len()) && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    if let Some((server, inner)) = id.split_once("::") {
        return (server_ok(server) && server != SERVER && valid_inner_id(inner)).then_some(ToolId::Inner(server, inner));
    }
    let (server, tool) = id.split_once('.')?;
    if !server_ok(server) || !(1..=64).contains(&tool.len())
        || !tool.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)) {
        return None;
    }
    Some(if server == SERVER { ToolId::Muya(tool) } else { ToolId::Server(server, tool) })
}

pub fn split_id(id: &str) -> Option<(&str, &str)> {
    match parse_id(id)? {
        ToolId::Muya(tool) => Some((SERVER, tool)),
        ToolId::Server(server, tool) | ToolId::Inner(server, tool) => Some((server, tool)),
    }
}

#[cfg(test)]
#[test]
fn tool_ids_keep_the_inner_separator_and_reject_invalid_bytes() {
    assert_eq!(parse_id("hub::Tracker.get/one::two"), Some(ToolId::Inner("hub", "Tracker.get/one::two")));
    assert_eq!(parse_id("hub.get.one"), Some(ToolId::Server("hub", "get.one")));
    assert_eq!(parse_id("muya.usage"), Some(ToolId::Muya("usage")));
    assert!(parse_id(&format!("{}::{}", "s".repeat(64), "x".repeat(128))).is_some());
    for bad in ["muya::usage", "hub::x y", "hub::x\u{200b}", "hub:", "hub::", "hub.foo::bar"] {
        assert_eq!(parse_id(bad), None, "{bad}");
    }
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
        .into_iter().chain(pack().map(|p| p.group))
        .map(|(g, what)| format!("{g} {} ({what})", MUYA_TOOL_META.iter().chain(native_tool_meta()).filter(|m| m.group == g).count()))
        .collect();
    format!("server muya, {} tools: {}.", MUYA_TOOL_META.len() + native_tool_meta().count(), groups.join("; "))
}
