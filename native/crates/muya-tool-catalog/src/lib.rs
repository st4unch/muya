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

pub use entry::{digest, entries, split_id, suggestions, CatalogEntry, SERVER};
pub use meta::{ToolMeta, GROUPS, MUYA_TOOL_META, NATIVE_TOOL_META};
pub use muya_tools::muya_tools_json;
pub use native_tools::native_tools_json;
pub use reply_format::ReplyFormat;
pub use search::{clip_query, model_candidates, tokenize, weak_hits, Index};
pub use search_model::{SearchCli, SearchMode, SearchModel, SEARCH_TIMEOUT};
pub use validate::validate_args;
