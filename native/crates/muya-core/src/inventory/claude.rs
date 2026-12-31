//! Claude sources: `~/.claude.json`, the four settings levels, MCP files and the file containers.

use super::lenient::{LBool, LList, LStr, Present};
use super::model::Raw;
use super::names::{self, HookBase};
use super::read::{self, Ctx};
use super::source::{Facts, Out, ProjectFacts};
use super::tol::Tol;
use super::walk::{self, Mode};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Env {
    pub home: PathBuf,
    pub managed: PathBuf,
    /// Canonical `~/.claude/plugins`.
    pub plugins: PathBuf,
}

#[derive(Clone)]
pub struct Root {
    pub raw: String,
    pub canon: PathBuf,
}

pub fn raw(tool: &str, kind: &str, origin: &str, name: &str, source: &str, path: &Path) -> Raw {
    Raw {
        tool: tool.into(),
        kind: kind.into(),
        origin: origin.into(),
        name: name.into(),
        source_id: source.into(),
        source_path: path.to_string_lossy().into_owned(),
        ..Raw::default()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct McpEntry {
    #[serde(rename = "type")]
    pub typ: LStr,
    pub command: LList,
    pub url: LStr,
    pub disabled: LBool,
    pub enabled: LBool,
}

pub type McpMap = BTreeMap<String, Tol<McpEntry>>;

/// Fill the reduced fields of an MCP row from its entry (PRD §2.3: names and hosts only).
pub fn fill_mcp(r: &mut Raw, e: &McpEntry) {
    let first = e.command.0.first().map(String::as_str).unwrap_or("");
    if let Some(url) = e.url.0.as_deref() {
        r.url_host = names::url_host(url);
    }
    if !first.is_empty() {
        r.command = names::program_name(first);
    }
    r.transport = match e.typ.0.as_deref() {
        Some(t @ ("stdio" | "http" | "sse" | "ws" | "local" | "remote")) => t.to_string(),
        _ if e.url.0.is_some() => "http".into(),
        _ if !first.is_empty() => "stdio".into(),
        _ => String::new(),
    };
    if e.disabled.0 == Some(true) || e.enabled.0 == Some(false) {
        r.base = "disabled".into();
    }
}

fn mcp_rows(
    map: &McpMap,
    tool: &str,
    origin: &str,
    source: &str,
    path: &Path,
    root: &str,
    rows: &mut Vec<Raw>,
) {
    for (name, e) in map {
        let mut r = raw(tool, "mcp", origin, name, source, path);
        r.root = root.into();
        fill_mcp(&mut r, &e.0);
        rows.push(r);
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProjectCfg {
    #[serde(rename = "mcpServers")]
    mcp_servers: Tol<McpMap>,
    #[serde(rename = "disabledMcpServers")]
    disabled: LList,
    #[serde(rename = "enabledMcpjsonServers")]
    enabled_json: LList,
    #[serde(rename = "disabledMcpjsonServers")]
    disabled_json: LList,
    #[serde(rename = "enableAllProjectMcpServers")]
    enable_all: LBool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaudeJson {
    #[serde(rename = "mcpServers")]
    mcp_servers: Option<McpMap>,
    projects: Option<BTreeMap<String, Tol<ProjectCfg>>>,
}

pub fn strip_slash(p: &str) -> &str {
    if p.len() > 1 {
        p.strip_suffix('/').unwrap_or(p)
    } else {
        p
    }
}

pub fn scan_config(env: &Env) -> Out {
    let path = env.home.join(".claude.json");
    let mut ctx = Ctx::new("claude:config");
    let mut out = Out::new();
    let file: Option<ClaudeJson> = read::read_json(&path, false, &mut ctx);
    out.status = status_of(&path, file.is_some());
    if let Some(f) = file {
        if let Some(map) = &f.mcp_servers {
            mcp_rows(map, "claude", "user", "claude:config", &path, "", &mut out.rows);
        }
        for (p, cfg) in f.projects.unwrap_or_default() {
            let cfg = cfg.0;
            let p = strip_slash(&p).to_string();
            mcp_rows(&cfg.mcp_servers.0, "claude", "local", "claude:config", &path, &p, &mut out.rows);
            out.facts.projects.insert(
                p,
                ProjectFacts {
                    disabled_servers: cfg.disabled.0,
                    enabled_mcpjson: cfg.enabled_json.0,
                    disabled_mcpjson: cfg.disabled_json.0,
                    enable_all: cfg.enable_all.0,
                },
            );
        }
    }
    out.finish(ctx)
}

fn status_of(path: &Path, parsed: bool) -> String {
    if parsed {
        "ok".into()
    } else if path.exists() {
        "partial".into()
    } else {
        "missing".into()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Handler {
    #[serde(rename = "type")]
    pub typ: LStr,
    pub command: LStr,
    pub args: Present,
    pub url: LStr,
    pub server: LStr,
    pub tool: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Group {
    pub matcher: LStr,
    pub hooks: Tol<Vec<Tol<Handler>>>,
}

pub type Hooks = BTreeMap<String, Tol<Vec<Tol<Group>>>>;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Settings {
    hooks: Option<Hooks>,
    #[serde(rename = "enabledPlugins")]
    enabled_plugins: Tol<BTreeMap<String, LBool>>,
    #[serde(rename = "skillOverrides")]
    skill_overrides: Tol<BTreeMap<String, LStr>>,
    #[serde(rename = "enabledMcpjsonServers")]
    enabled_json: LList,
    #[serde(rename = "disabledMcpjsonServers")]
    disabled_json: LList,
    #[serde(rename = "enableAllProjectMcpServers")]
    enable_all: LBool,
    #[serde(rename = "syncClaudeAiPlugins")]
    sync_plugins: LBool,
    #[serde(rename = "syncClaudeAiSkills")]
    sync_skills: LBool,
    #[serde(rename = "managedMcpServers")]
    managed_mcp: Tol<McpMap>,
    #[serde(rename = "allowedMcpServers")]
    allowed: Present,
    #[serde(rename = "deniedMcpServers")]
    denied: Present,
}

/// Where a hook's origin data comes from; plugin hooks add the plugin link.
pub struct HookSite<'a> {
    pub tool: &'a str,
    pub origin: &'a str,
    pub source: &'a str,
    pub path: &'a Path,
    pub root: &'a str,
    pub base: &'a HookBase,
    pub plugin_id: &'a str,
    pub plugin_key: &'a str,
    pub plugin_scope: &'a str,
}

fn ident(s: &str) -> String {
    let ok = !s.is_empty()
        && s.chars().count() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '+' | '-' | ':'));
    if ok {
        s.to_string()
    } else {
        String::new()
    }
}

pub fn hook_rows(hooks: &Hooks, site: &HookSite, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for (event, groups) in hooks {
        let mut pos = 0u32;
        for group in &groups.0 {
            let matcher = names::hook_text(group.0.matcher.0.as_deref().unwrap_or_default(), 200);
            for handler in &group.0.hooks.0 {
                let h = &handler.0;
                let mut r = raw(site.tool, "hook", site.origin, event, site.source, site.path);
                r.root = site.root.into();
                r.plugin_id = site.plugin_id.into();
                r.plugin_key = site.plugin_key.into();
                r.plugin_scope = site.plugin_scope.into();
                r.event = event.chars().take(64).collect();
                r.matcher = matcher.clone();
                r.pos = pos;
                pos += 1;
                let typ = h.typ.0.as_deref().unwrap_or(if h.command.0.is_some() { "command" } else { "" });
                r.handler_type = match typ {
                    "command" | "http" | "mcp_tool" | "prompt" | "agent" => typ.into(),
                    _ => "unknown".into(),
                };
                match typ {
                    "command" => {
                        if let Some(cmd) = h.command.0.as_deref() {
                            let s = if h.args.0 {
                                names::hook_exec(cmd, site.base)
                            } else {
                                names::hook_script(cmd, site.base, &mut ctx.touched)
                            };
                            r.script = names::hook_text(&s.name, 128);
                            r.command = s.path.as_deref().filter(|_| s.runs).map_or_else(
                                || names::hook_text(&names::program_name(cmd), 128),
                                |path| names::show_hook(path, &site.base.home),
                            );
                            if let Some(p) = s.path {
                                r.script_path = std::fs::canonicalize(&p)
                                    .unwrap_or(p)
                                    .to_string_lossy()
                                    .into_owned();
                            }
                            if s.missing {
                                r.diagnostics.push("missing-script".into());
                            }
                        }
                    }
                    "http" => {
                        r.transport = "http".into();
                        r.url_host = h.url.0.as_deref().map(names::url_host).unwrap_or_default();
                    }
                    "mcp_tool" => {
                        r.mcp_server = ident(h.server.0.as_deref().unwrap_or(""));
                        r.mcp_tool = ident(h.tool.0.as_deref().unwrap_or(""));
                    }
                    _ => {}
                }
                rows.push(r);
            }
        }
    }
}

fn settings_facts(s: &Settings) -> Facts {
    let mut f = Facts::default();
    for (k, v) in &s.enabled_plugins.0 {
        if let Some(b) = v.0 {
            f.enabled_plugins.insert(k.clone(), b);
        }
    }
    for (k, v) in &s.skill_overrides.0 {
        if let Some(v) = &v.0 {
            f.skill_overrides.insert(k.clone(), v == "off");
        }
    }
    f.enabled_mcpjson = s.enabled_json.0.clone();
    f.disabled_mcpjson = s.disabled_json.0.clone();
    f.enable_all = s.enable_all.0;
    f.sync_plugins = s.sync_plugins.0;
    f.sync_skills = s.sync_skills.0;
    f.policy = s.allowed.0 || s.denied.0;
    f
}

/// One settings file: hooks (and managed servers) as rows, the listed names as facts.
fn read_settings(
    path: &Path,
    origin: &str,
    source: &str,
    root: &str,
    base: &HookBase,
    out: &mut Out,
    ctx: &mut Ctx,
) -> bool {
    let Some(s) = read::read_json::<Settings>(path, false, ctx) else {
        return path.exists();
    };
    if let Some(h) = &s.hooks {
        let site = HookSite {
            tool: "claude",
            origin,
            source,
            path,
            root,
            base,
            plugin_id: "",
            plugin_key: "",
            plugin_scope: "",
        };
        hook_rows(h, &site, ctx, &mut out.rows);
    }
    if origin == "managed" {
        mcp_rows(&s.managed_mcp.0, "claude", "managed", source, path, "", &mut out.rows);
    }
    out.facts.merge(settings_facts(&s));
    true
}

pub fn scan_settings_user(env: &Env) -> Out {
    let path = env.home.join(".claude/settings.json");
    let mut ctx = Ctx::new("claude:settings:user");
    let mut out = Out::new();
    let base = HookBase {
        home: env.home.clone(),
        ..HookBase::default()
    };
    let seen = read_settings(&path, "user", "claude:settings:user", "", &base, &mut out, &mut ctx);
    out.status = if seen { "ok" } else { "missing" }.into();
    out.finish(ctx)
}

/// `level` is `project` or `local`. A file that is the user-scope one (HOME as root) is skipped.
pub fn scan_settings_root(env: &Env, root: &Root, level: &str) -> Out {
    let id = format!("claude:settings:{level}");
    let file = if level == "local" { "settings.local.json" } else { "settings.json" };
    let path = root.canon.join(".claude").join(file);
    let mut ctx = Ctx::new(&id);
    let mut out = Out::new();
    ctx.touch(&path);
    let user_file = env.home.join(".claude/settings.json");
    let same = level == "project" && walk::dev_ino(&path).is_some() && walk::dev_ino(&path) == walk::dev_ino(&user_file);
    if same {
        out.status = "ok".into();
        return out.finish(ctx);
    }
    let base = HookBase {
        home: env.home.clone(),
        project: Some(root.canon.clone()),
        plugin: None,
    };
    let seen = read_settings(&path, level, &id, &root.raw, &base, &mut out, &mut ctx);
    out.status = if seen { "ok" } else { "missing" }.into();
    out.finish(ctx)
}

pub fn scan_settings_managed(env: &Env) -> Out {
    let mut ctx = Ctx::new("claude:settings:managed");
    let mut out = Out::new();
    let base = HookBase {
        home: env.home.clone(),
        ..HookBase::default()
    };
    let main = env.managed.join("managed-settings.json");
    let mut any = read_settings(&main, "managed", "claude:settings:managed", "", &base, &mut out, &mut ctx);
    let dir = env.managed.join("managed-settings.d");
    for e in walk::list_dir(&dir, &mut ctx) {
        if e.name.ends_with(".json") && !e.name.starts_with('.') {
            any |= read_settings(&e.path, "managed", "claude:settings:managed", "", &base, &mut out, &mut ctx);
        }
    }
    out.status = if any { "ok" } else { "missing" }.into();
    out.finish(ctx)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct McpFile {
    #[serde(rename = "mcpServers")]
    mcp_servers: Option<McpMap>,
}

fn scan_mcp_file(
    path: &Path,
    id: &str,
    origin: &str,
    root: &str,
    present_fact: bool,
) -> Out {
    let mut ctx = Ctx::new(id);
    let mut out = Out::new();
    let file: Option<McpFile> = read::read_json(path, false, &mut ctx);
    out.status = status_of(path, file.is_some());
    if present_fact && path.is_file() {
        out.facts.present = true;
    }
    if let Some(f) = file {
        match f.mcp_servers {
            Some(map) => mcp_rows(&map, "claude", origin, id, path, root, &mut out.rows),
            None => ctx.warn("container-missing", path),
        }
    }
    out.finish(ctx)
}

pub fn scan_mcp_managed(env: &Env) -> Out {
    scan_mcp_file(&env.managed.join("managed-mcp.json"), "claude:mcp:managed", "managed", "", true)
}

pub fn scan_mcp_project(root: &Root) -> Out {
    scan_mcp_file(&root.canon.join(".mcp.json"), "claude:mcp:project", "project", &root.raw, false)
}

fn reserved(name: &str) -> bool {
    name == "anthropic-skills" || name.starts_with("anthropic-skills:")
}

fn nice_name(fm_name: &str, fallback: &str) -> String {
    let n = ident(fm_name);
    if n.is_empty() { fallback.to_string() } else { n }
}

/// One container kind of one `.claude` directory.
struct Site<'a> {
    origin: &'a str,
    source: &'a str,
    root: &'a str,
    depth: u32,
    parent: bool,
}

fn emit_skills(c: &Path, mode: &Mode, s: &Site, user_scope: bool, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for f in walk::list_skills(c, mode, ctx) {
        if reserved(&f.name) || (user_scope && f.name.eq_ignore_ascii_case("synced")) {
            continue;
        }
        let mut r = raw("claude", "skill", s.origin, &f.name, s.source, c);
        r.root = s.root.into();
        if f.case_diag {
            r.diagnostics.push("skill-file-case".into());
        }
        if s.parent {
            r.diagnostics.push("from-parent-folder".into());
        }
        match (&f.file, f.escaped) {
            (Some(file), false) => {
                r.description = read::read_front_matter(file, ctx).description;
                r.file = file.to_string_lossy().into_owned();
            }
            _ => r.diagnostics.push("symlink-escape".into()),
        }
        r.depth = s.depth;
        rows.push(r);
    }
}

fn emit_md(c: &Path, mode: &Mode, kind: &str, s: &Site, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for f in walk::walk_md(c, mode, ctx) {
        let mut parts = f.subdirs.clone();
        parts.push(f.stem.clone());
        let joined = parts.join(":");
        if kind == "command" && reserved(&joined) {
            continue;
        }
        let mut r = raw("claude", kind, s.origin, &f.stem, s.source, c);
        r.root = s.root.into();
        r.depth = s.depth;
        if s.parent {
            r.diagnostics.push("from-parent-folder".into());
        }
        if f.escaped {
            r.diagnostics.push("symlink-escape".into());
        } else {
            let fm = read::read_front_matter(&f.path, ctx);
            r.description = fm.description;
            r.file = f.path.to_string_lossy().into_owned();
            if kind == "agent" {
                r.name = nice_name(&fm.name, &f.stem);
                if fm.has_mcp_servers {
                    r.diagnostics.push("inline-mcp-servers".into());
                }
            }
        }
        if kind == "command" {
            r.name = joined;
        }
        rows.push(r);
    }
}

fn skip_hook_file(name: &str) -> bool {
    name.starts_with('.')
        || [".bak", ".example", ".md", ".disabled"]
            .iter()
            .any(|s| name.ends_with(s))
}

fn emit_hook_files(c: &Path, mode: &Mode, s: &Site, home: &Path, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for e in walk::list_dir(c, ctx) {
        if skip_hook_file(&e.name) || !std::fs::metadata(&e.path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let mut r = raw("claude", "hook", s.origin, &e.name, s.source, c);
        r.root = s.root.into();
        r.base = "file-hook".into();
        r.script = names::safe_basename(&e.name);
        let canon = std::fs::canonicalize(&e.path).unwrap_or_else(|_| e.path.clone());
        let escaped = matches!(mode, Mode::Contained { .. }) && !mode_inside(mode, &canon);
        if escaped {
            r.diagnostics.push("symlink-escape".into());
        } else {
            r.command = names::show_hook(&e.path, home);
            r.file = canon.to_string_lossy().into_owned();
            r.script_path = r.file.clone();
        }
        rows.push(r);
    }
}

fn mode_inside(mode: &Mode, canon: &Path) -> bool {
    match mode {
        Mode::Free => true,
        Mode::Contained { container, escaped } => !escaped && canon.starts_with(container),
    }
}

pub fn scan_files_user(env: &Env) -> Out {
    let mut ctx = Ctx::new("claude:files:user");
    let mut out = Out::new();
    let dir = env.home.join(".claude");
    let s = Site { origin: "user", source: "claude:files:user", root: "", depth: 0, parent: false };
    emit_skills(&dir.join("skills"), &Mode::Free, &s, true, &mut ctx, &mut out.rows);
    emit_md(&dir.join("agents"), &Mode::Free, "agent", &s, &mut ctx, &mut out.rows);
    emit_md(&dir.join("commands"), &Mode::Free, "command", &s, &mut ctx, &mut out.rows);
    emit_hook_files(&dir.join("hooks"), &Mode::Free, &s, &env.home, &mut ctx, &mut out.rows);
    out.finish(ctx)
}

pub fn scan_files_managed(env: &Env) -> Out {
    let mut ctx = Ctx::new("claude:files:managed");
    let mut out = Out::new();
    let c = env.managed.join(".claude/skills");
    ctx.touch(&c);
    out.status = if c.is_dir() { "ok" } else { "missing" }.into();
    let s = Site { origin: "managed", source: "claude:files:managed", root: "", depth: 0, parent: false };
    emit_skills(&c, &Mode::Free, &s, false, &mut ctx, &mut out.rows);
    out.finish(ctx)
}

/// Containers already scanned as user or managed ones: a root-scoped twin is skipped.
fn same_container_set(env: &Env) -> HashSet<(u64, u64)> {
    let mut set = HashSet::new();
    let user = env.home.join(".claude");
    for k in ["skills", "agents", "commands", "hooks"] {
        set.extend(walk::dev_ino(&user.join(k)));
    }
    set.extend(walk::dev_ino(&env.managed.join(".claude/skills")));
    set
}

pub fn scan_files_project(env: &Env, root: &Root) -> Out {
    let mut ctx = Ctx::new("claude:files:project");
    let mut out = Out::new();
    let skip = same_container_set(env);
    let id = "claude:files:project";
    let mut levels: Vec<(PathBuf, u32, bool)> = vec![(root.canon.clone(), 0, false)];
    for (i, p) in walk::parents_to_repo(&root.canon, &mut ctx).into_iter().enumerate() {
        levels.push((p, i as u32 + 1, true));
    }
    for (owner, depth, parent) in levels {
        let s = Site { origin: "project", source: id, root: &root.raw, depth, parent };
        let kinds: &[&str] = if parent { &["skills", "commands", "agents"] } else { &["skills", "commands", "agents", "hooks"] };
        for kind in kinds {
            let c = owner.join(".claude").join(kind);
            let Some(mode) = walk::project_container(&owner, &c, &mut ctx) else { continue };
            if walk::dev_ino(&c).is_some_and(|d| skip.contains(&d)) {
                continue;
            }
            match *kind {
                "skills" => emit_skills(&c, &mode, &s, false, &mut ctx, &mut out.rows),
                "commands" => emit_md(&c, &mode, "command", &s, &mut ctx, &mut out.rows),
                "agents" => emit_md(&c, &mode, "agent", &s, &mut ctx, &mut out.rows),
                _ => emit_hook_files(&c, &mode, &s, &env.home, &mut ctx, &mut out.rows),
            }
        }
    }
    out.finish(ctx)
}
