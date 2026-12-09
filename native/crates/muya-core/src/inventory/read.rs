//! Bounded reads and typed decoding. A warning carries a fixed code and a path, never a parser
//! message or an excerpt (PRD §2.3).

use super::model::Warning;
use serde::de::DeserializeOwned;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_CONFIG: u64 = 8 * 1024 * 1024;
pub const MAX_MARKDOWN: u64 = 16 * 1024;

pub enum ReadErr {
    Missing,
    TooLarge,
    Unreadable,
}

/// Collects what a source touched (fingerprint input) and what went wrong (warnings).
#[derive(Default)]
pub struct Ctx {
    pub source: String,
    pub touched: Vec<PathBuf>,
    pub warnings: Vec<Warning>,
}

impl Ctx {
    pub fn new(source: &str) -> Ctx {
        Ctx {
            source: source.to_string(),
            ..Ctx::default()
        }
    }
    pub fn touch(&mut self, p: &Path) {
        self.touched.push(p.to_path_buf());
    }
    pub fn warn(&mut self, code: &str, path: &Path) {
        let w = Warning {
            code: code.to_string(),
            path: path.to_string_lossy().into_owned(),
            source: self.source.clone(),
        };
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }
    pub fn has_unreadable(&self) -> bool {
        self.warnings.iter().any(|w| w.code == "unreadable")
    }
}

pub fn read_file(path: &Path, limit: u64, ctx: &mut Ctx) -> Result<Vec<u8>, ReadErr> {
    ctx.touch(path);
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ReadErr::Missing),
        Err(_) => return Err(ReadErr::Unreadable),
    };
    if !meta.is_file() {
        return Err(ReadErr::Missing);
    }
    if meta.len() > limit {
        return Err(ReadErr::TooLarge);
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut buf))
        .map_err(|_| ReadErr::Unreadable)?;
    if buf.len() as u64 > limit {
        return Err(ReadErr::TooLarge);
    }
    Ok(buf)
}

/// Read and decode a JSON config file; at most one warning per file.
pub fn read_json<T: DeserializeOwned>(path: &Path, jsonc: bool, ctx: &mut Ctx) -> Option<T> {
    let bytes = match read_file(path, MAX_CONFIG, ctx) {
        Ok(b) => b,
        Err(ReadErr::Missing) => return None,
        Err(ReadErr::TooLarge) => {
            ctx.warn("too-large", path);
            return None;
        }
        Err(ReadErr::Unreadable) => {
            ctx.warn("unreadable", path);
            return None;
        }
    };
    let decoded = if jsonc {
        match std::str::from_utf8(&bytes) {
            Ok(text) => serde_json::from_str::<T>(&strip_jsonc(text)),
            Err(_) => {
                ctx.warn("parse-error", path);
                return None;
            }
        }
    } else {
        serde_json::from_slice::<T>(&bytes)
    };
    match decoded {
        Ok(v) => Some(v),
        Err(e) => {
            let code = if e.classify() == serde_json::error::Category::Data {
                "wrong-type"
            } else {
                "parse-error"
            };
            ctx.warn(code, path);
            None
        }
    }
}

/// Remove comments and trailing commas outside strings (PRD D14). Interprets no value.
pub fn strip_jsonc(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(&n) = chars.get(i + 1) {
                    out.push(n);
                    i += 1;
                }
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            ',' => {
                let mut j = i + 1;
                loop {
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'/') {
                        while j < chars.len() && chars[j] != '\n' {
                            j += 1;
                        }
                    } else if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'*') {
                        j += 2;
                        while j + 1 < chars.len() && !(chars[j] == '*' && chars[j + 1] == '/') {
                            j += 1;
                        }
                        j += 2;
                    } else {
                        break;
                    }
                }
                if !matches!(chars.get(j), Some('}') | Some(']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct FrontMatter {
    pub name: String,
    pub description: String,
    pub has_mcp_servers: bool,
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

/// Only `name`, `description` and the presence of top-level `mcpServers` are used (PRD §2.3).
pub fn front_matter(text: &str) -> FrontMatter {
    let mut fm = FrontMatter::default();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return fm;
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let mut i = 0;
    while i < block.len() {
        let line = block[i];
        i += 1;
        let top_level = !line.starts_with(char::is_whitespace);
        let Some((key, rest)) = line.split_once(':').filter(|_| top_level) else {
            continue;
        };
        match key.trim() {
            "mcpServers" => fm.has_mcp_servers = true,
            "name" => fm.name = unquote(rest),
            "description" => {
                let rest = rest.trim();
                if matches!(rest.chars().next(), Some('>') | Some('|')) {
                    let mut parts = Vec::new();
                    while i < block.len() && block[i].starts_with(char::is_whitespace) {
                        parts.push(block[i].trim());
                        i += 1;
                    }
                    fm.description = parts.join(" ");
                } else {
                    fm.description = unquote(rest);
                }
            }
            _ => {}
        }
    }
    fm.description = fm.description.chars().take(200).collect();
    fm
}

/// Front matter of a Markdown file: the first 16 KiB only. Empty when it cannot be read.
pub fn read_front_matter(path: &Path, ctx: &mut Ctx) -> FrontMatter {
    ctx.touch(path);
    let mut buf = Vec::new();
    let ok = std::fs::File::open(path)
        .and_then(|f| f.take(MAX_MARKDOWN).read_to_end(&mut buf))
        .is_ok();
    if !ok {
        return FrontMatter::default();
    }
    front_matter(&String::from_utf8_lossy(&buf))
}

/// The text of a config file with JSONC removed when asked; one warning on failure.
pub fn read_text(path: &Path, jsonc: bool, ctx: &mut Ctx) -> Option<String> {
    let bytes = match read_file(path, MAX_CONFIG, ctx) {
        Ok(b) => b,
        Err(ReadErr::Missing) => return None,
        Err(ReadErr::TooLarge) => {
            ctx.warn("too-large", path);
            return None;
        }
        Err(ReadErr::Unreadable) => {
            ctx.warn("unreadable", path);
            return None;
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        ctx.warn("parse-error", path);
        return None;
    };
    Some(if jsonc { strip_jsonc(&text) } else { text })
}

pub fn decode<T: DeserializeOwned>(text: &str, path: &Path, ctx: &mut Ctx) -> Option<T> {
    match serde_json::from_str::<T>(text) {
        Ok(v) => Some(v),
        Err(e) => {
            let code = if e.classify() == serde_json::error::Category::Data { "wrong-type" } else { "parse-error" };
            ctx.warn(code, path);
            None
        }
    }
}
