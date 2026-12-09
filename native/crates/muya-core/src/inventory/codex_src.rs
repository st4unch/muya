//! Codex sources. MCP servers and plugins come from the CLI (PRD D7, D18); `config.toml` is
//! read for header names only, never a value, and never through a TOML parser.

use super::claude::{self, Env, HookSite, Hooks, Root};
use super::lenient::{LBool, LStr};
use super::model::Raw;
use super::names::{self, HookBase};
use super::read::{self, Ctx};
use super::source::Out;
use super::tol::Tol;
use super::walk::{self, Mode};
use serde::Deserialize;
use std::path::Path;

#[derive(Default, Debug, PartialEq)]
pub struct Headers {
    pub mcp: Vec<String>,
    pub agents: Vec<String>,
    pub hooks: Vec<String>,
}

fn key_path(header: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in header.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') => quote = Some(c),
            (None, '.') => out.push(std::mem::take(&mut cur).trim().to_string()),
            (None, c) => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Table-header lines only. A header-looking line inside a multi-line string is not one.
pub fn header_scan(text: &str) -> Headers {
    let mut h = Headers::default();
    let mut open: Option<&str> = None;
    let push = |v: &mut Vec<String>, n: &str| {
        if !n.is_empty() && !v.iter().any(|x| x == n) {
            v.push(n.to_string());
        }
    };
    for line in text.lines() {
        if let Some(d) = open {
            if line.contains(d) {
                open = None;
            }
            continue;
        }
        let t = line.trim();
        if t.starts_with('[') {
            let inner = t.trim_start_matches('[');
            let end = if t.starts_with("[[") { inner.find("]]") } else { inner.find(']') };
            if let Some(end) = end {
                let path = key_path(&inner[..end]);
                match (path.first().map(String::as_str), path.get(1)) {
                    (Some("mcp_servers"), Some(n)) => push(&mut h.mcp, n),
                    (Some("agents"), Some(n)) => push(&mut h.agents, n),
                    (Some("hooks"), Some(n)) if n != "state" => push(&mut h.hooks, n),
                    _ => {}
                }
            }
            continue;
        }
        for d in ["\"\"\"", "'''"] {
            if line.matches(d).count() % 2 == 1 {
                open = Some(d);
            }
        }
    }
    h
}

fn read_headers(path: &Path, ctx: &mut Ctx) -> Option<Headers> {
    let bytes = match read::read_file(path, read::MAX_CONFIG, ctx) {
        Ok(b) => b,
        Err(read::ReadErr::Missing) => return None,
        Err(read::ReadErr::TooLarge) => {
            ctx.warn("too-large", path);
            return None;
        }
        Err(read::ReadErr::Unreadable) => {
            ctx.warn("unreadable", path);
            return None;
        }
    };
    Some(header_scan(&String::from_utf8_lossy(&bytes)))
}

/// Header names of `config.toml`, empty when the file is absent or unreadable.
pub fn headers_of(path: &Path, ctx: &mut Ctx) -> Headers {
    read_headers(path, ctx).unwrap_or_default()
}

pub fn scan_config_headers(path: &Path, origin: &str, root: &str) -> Out {
    let mut ctx = Ctx::new("codex:config.toml");
    let mut out = Out::new();
    match read_headers(path, &mut ctx) {
        None => out.status = "missing".into(),
        Some(h) => {
            out.status = "partial".into();
            out.code = "codex-config-headers-only".into();
            for n in &h.agents {
                let mut r = claude::raw("codex", "agent", origin, n, "codex:config.toml", path);
                r.root = root.into();
                out.rows.push(r);
            }
            for ev in &h.hooks {
                let mut r = claude::raw("codex", "hook", origin, ev, "codex:config.toml", path);
                r.root = root.into();
                r.event = ev.chars().take(64).collect();
                out.rows.push(r);
            }
        }
    }
    out.finish(ctx)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Transport {
    #[serde(rename = "type")]
    typ: LStr,
    url: LStr,
    command: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct McpRow {
    name: LStr,
    enabled: LBool,
    transport: Tol<Transport>,
}

/// Rows of `codex mcp list --json`; `None` when the output does not decode.
pub fn decode_mcp(bytes: &[u8], user_headers: &Headers, root_headers: Option<&Headers>, root: &str, source: &str) -> Option<Vec<Raw>> {
    let rows: Vec<Tol<McpRow>> = serde_json::from_slice(bytes).ok()?;
    let mut out = Vec::new();
    for row in rows {
        let row = row.0;
        let Some(name) = row.name.0 else { continue };
        let origin = match root_headers {
            Some(h) if h.mcp.contains(&name) => "project",
            Some(_) => "unknown",
            None if user_headers.mcp.contains(&name) => "user",
            None => "unknown",
        };
        let mut r = claude::raw("codex", "mcp", origin, &name, source, Path::new(""));
        r.source_path.clear();
        r.root = root.into();
        let t = row.transport.0;
        r.transport = match t.typ.0.as_deref() {
            Some(x @ ("stdio" | "streamable_http" | "http" | "sse")) => x.to_string(),
            _ => String::new(),
        };
        if let Some(u) = t.url.0.as_deref() {
            r.url_host = names::url_host(u);
        }
        if let Some(c) = t.command.0.as_deref() {
            r.command = names::program_name(c);
        }
        r.base = match row.enabled.0 {
            Some(false) => "disabled",
            _ => "",
        }
        .into();
        out.push(r);
    }
    Some(out)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PluginEntry {
    name: LStr,
    #[serde(rename = "pluginId")]
    plugin_id: LStr,
    enabled: LBool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PluginList {
    installed: Option<Vec<Tol<PluginEntry>>>,
}

pub fn decode_plugins(bytes: &[u8]) -> Option<Vec<Raw>> {
    let list: PluginList = serde_json::from_slice(bytes).ok()?;
    let mut out = Vec::new();
    for e in list.installed.unwrap_or_default() {
        let e = e.0;
        let Some(name) = e.name.0.as_deref().map(names::safe_basename).filter(|n| !n.is_empty()) else { continue };
        let mut r = claude::raw("codex", "plugin", "user", &name, "codex:plugins", Path::new(""));
        r.plugin_id = e.plugin_id.0.as_deref().map(names::safe_basename).unwrap_or_default();
        r.base = if e.enabled.0 == Some(false) { "disabled".into() } else { String::new() };
        out.push(r);
    }
    Some(out)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HooksFile {
    hooks: Option<Hooks>,
}

fn hooks_file(path: &Path, origin: &str, source: &str, root: &str, base: &HookBase, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    let Some(text) = read::read_text(path, false, ctx) else { return };
    let hooks = match read::decode::<HooksFile>(&text, path, ctx) {
        Some(f) => f.hooks,
        None => None,
    };
    let Some(hooks) = hooks else { return };
    let site = HookSite { tool: "codex", origin, source, path, root, base, plugin_id: "", plugin_key: "", plugin_scope: "" };
    claude::hook_rows(&hooks, &site, ctx, rows);
}

fn skills_in(c: &Path, mode: &Mode, origin: &str, source: &str, root: &str, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for f in walk::list_skills(c, mode, ctx) {
        let mut r = claude::raw("codex", "skill", origin, &f.name, source, c);
        r.root = root.into();
        match (&f.file, f.escaped) {
            (Some(file), false) => {
                r.description = read::read_front_matter(file, ctx).description;
                r.file = file.to_string_lossy().into_owned();
            }
            _ => r.diagnostics.push("symlink-escape".into()),
        }
        if f.case_diag {
            r.diagnostics.push("skill-file-case".into());
        }
        rows.push(r);
    }
}

pub fn scan_files_user(env: &Env) -> Out {
    let mut ctx = Ctx::new("codex:files:user");
    let mut out = Out::new();
    let src = "codex:files:user";
    skills_in(&env.home.join(".codex/skills"), &Mode::Free, "user", src, "", &mut ctx, &mut out.rows);
    skills_in(&env.home.join(".agents/skills"), &Mode::Free, "user", src, "", &mut ctx, &mut out.rows);
    let agents = env.home.join(".codex/agents");
    for e in walk::list_dir(&agents, &mut ctx) {
        if e.name.starts_with('.') || !std::fs::metadata(&e.path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let stem = e.name.rsplit_once('.').map(|x| x.0).unwrap_or(&e.name);
        let mut r = claude::raw("codex", "agent", "user", stem, src, &agents);
        r.file = e.path.to_string_lossy().into_owned();
        out.rows.push(r);
    }
    let base = HookBase { home: env.home.clone(), ..HookBase::default() };
    hooks_file(&env.home.join(".codex/hooks.json"), "user", src, "", &base, &mut ctx, &mut out.rows);
    out.finish(ctx)
}

pub fn scan_files_project(env: &Env, root: &Root) -> Out {
    let mut ctx = Ctx::new("codex:files:project");
    let mut out = Out::new();
    let src = "codex:files:project";
    let skills = root.canon.join(".agents/skills");
    if let Some(mode) = walk::project_container(&root.canon, &skills, &mut ctx) {
        skills_in(&skills, &mode, "project", src, &root.raw, &mut ctx, &mut out.rows);
    }
    let base = HookBase { home: env.home.clone(), project: Some(root.canon.clone()), plugin: None };
    hooks_file(&root.canon.join(".codex/hooks.json"), "project", src, &root.raw, &base, &mut ctx, &mut out.rows);
    out.finish(ctx)
}
