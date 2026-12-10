//! Muya tool catalog (PRD docs/prd-mcp-gateway.md §5.2).

// The tools/list literal is one large json! macro; 45 tools outgrow the default 128.
#![recursion_limit = "512"]

mod entry;
mod meta;
mod muya_tools;
mod search;
mod validate;

pub use entry::{digest, entries, split_id, suggestions, CatalogEntry, SERVER};
pub use meta::{ToolMeta, GROUPS, MUYA_TOOL_META};
pub use muya_tools::muya_tools_json;
pub use search::{clip_query, tokenize, Index};
pub use validate::validate_args;
