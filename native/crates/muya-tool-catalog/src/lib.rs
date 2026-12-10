//! Muya tool catalog (PRD docs/prd-mcp-gateway.md §5.2).

// The tools/list literal is one large json! macro; 45 tools outgrow the default 128.
#![recursion_limit = "512"]

mod muya_tools;

pub use muya_tools::muya_tools_json;
