//! Muya tool catalog (PRD docs/prd-mcp-gateway.md §5.2).

// The tools/list literal is one large json! macro; 45 tools outgrow the default 128.
#![recursion_limit = "512"]

mod entry;
mod meta;
mod muya_tools;
mod native_tools;
mod reply_format;
mod search;
mod search_model;
mod validate;

pub use entry::{digest, entries, parse_id, split_id, suggestions, valid_inner_id, CatalogEntry, ToolId, SERVER};
pub use meta::{ToolMeta, GROUPS, MUYA_TOOL_META, NATIVE_TOOL_META};
pub use muya_tools::muya_tools_json;
pub use native_tools::native_tools_json;
pub use reply_format::ReplyFormat;
pub use search::{clip_query, model_candidates, tokenize, weak_hits, Index};
pub use search_model::{SearchCli, SearchMode, SearchModel, SEARCH_TIMEOUT};
pub use validate::validate_args;

/// Tools supplied by a companion build, in wire order.
#[derive(Clone, Copy)]
pub struct ToolPack {
    pub group: (&'static str, &'static str),
    /// Whether this pack is open now. It is asked again each time: a process that runs for days must not keep the first answer.
    pub available: fn() -> bool,
    /// What a caller is told who names a tool of this pack while it is closed.
    pub closed: &'static str,
    pub title: &'static str,
    pub meta: &'static [ToolMeta],
    pub tools: fn() -> serde_json::Value,
}

static PACK: std::sync::OnceLock<ToolPack> = std::sync::OnceLock::new();

/// Install once per process, before any catalog use.
pub fn install(pack: ToolPack) {
    assert!(PACK.set(pack).is_ok(), "tool pack already installed");
}

/// The pack while it is open: the catalog, the digest and the search know its tools only then.
pub fn pack() -> Option<&'static ToolPack> {
    PACK.get().filter(|p| (p.available)())
}

/// Why the tool `name` is not here, when it belongs to a pack that is closed now.
pub fn closed(name: &str) -> Option<&'static str> {
    PACK.get().filter(|p| p.meta.iter().any(|m| m.name == name) && !(p.available)()).map(|p| p.closed)
}

// Keep the provider tools last among the native tools, as in the shipped list.
fn pack_at() -> usize {
    NATIVE_TOOL_META.iter().position(|m| m.name == "model_provider_propose").unwrap_or(NATIVE_TOOL_META.len())
}

pub fn native_tool_meta() -> impl Iterator<Item = &'static ToolMeta> {
    let (base, providers) = NATIVE_TOOL_META.split_at(pack_at());
    base.iter().chain(pack().into_iter().flat_map(|p| p.meta)).chain(providers)
}

/// Shared by the broker and sidecar, but not part of the tab-session catalog.
pub const REQUEST_TOOLS: &str = "request_tools";
pub const REQUEST_TOOL_GROUPS: [(&str, &str); 7] = [
    ("ssh", "Use configured SSH servers without changing their definitions."),
    ("secrets", "Read or manage Password Store entries."),
    ("mcp", "Search and use tools on connected MCP servers."),
    ("skills", "Find and read skills and their resources."),
    ("sessions", "Read, open, or interact with sessions and terminals."),
    ("operations", "Find and run saved operations."),
    ("schedules", "Read or manage scheduled work."),
];
