//! opencode sources: `opencode.json(c)` and the `.opencode` / `~/.config/opencode` folders.

use super::claude::{self, Env, McpEntry, McpMap, Root};
use super::lenient::{LList, Present};
use super::model::Raw;
use super::names;
use super::read::{self, Ctx};
use super::source::Out;
use super::tol::Tol;
use super::walk::{self, Mode};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Default)]
#[serde(default)]
struct ServersWrap {
    servers: Tol<McpMap>,
}

/// First pass: `mcp.<name>`, and the other keys that name agents, commands and plugins.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ConfigA {
    mcp: Tol<McpMap>,
    agent: Tol<BTreeMap<String, Present>>,
    command: Tol<BTreeMap<String, Present>>,
    plugin: LList,
}

/// Second pass: `mcp.servers.<name>`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ConfigB {
    mcp: Tol<ServersWrap>,
}

fn config_file(dir: &Path, ctx: &mut Ctx) -> Option<(PathBuf, bool)> {
    for (name, jsonc) in [("opencode.json", false), ("opencode.jsonc", true)] {
        let p = dir.join(name);
        ctx.touch(&p);
        if p.is_file() {
            return Some((p, jsonc));
        }
    }
    None
}

fn read_config(dirs: &[PathBuf], origin: &str, source: &str, root: &str, out: &mut Out, ctx: &mut Ctx) -> bool {
    let mut any = false;
    for dir in dirs {
        let Some((path, jsonc)) = config_file(dir, ctx) else { continue };
        any = true;
        let Some(text) = read::read_text(&path, jsonc, ctx) else { continue };
        let Some(a) = read::decode::<ConfigA>(&text, &path, ctx) else { continue };
        let b = read::decode::<ConfigB>(&text, &path, ctx).unwrap_or_default();
        let nested = !b.mcp.0.servers.0.is_empty();
        let mut servers: Vec<(&String, &McpEntry)> = Vec::new();
        for (n, e) in &a.mcp.0 {
            if !(nested && n == "servers") {
                servers.push((n, &e.0));
            }
        }
        servers.extend(b.mcp.0.servers.0.iter().map(|(n, e)| (n, &e.0)));
        for (name, e) in servers {
            let mut r = claude::raw("opencode", "mcp", origin, name, source, &path);
            r.root = root.into();
            claude::fill_mcp(&mut r, e);
            out.rows.push(r);
        }
        for (kind, map) in [("agent", &a.agent.0), ("command", &a.command.0)] {
            for name in map.keys() {
                let mut r = claude::raw("opencode", kind, origin, name, source, &path);
                r.root = root.into();
                out.rows.push(r);
            }
        }
        for spec in &a.plugin.0 {
            let name = names::safe_basename(spec);
            if name.is_empty() {
                continue;
            }
            let mut r = claude::raw("opencode", "plugin", origin, &name, source, &path);
            r.root = root.into();
            out.rows.push(r);
        }
    }
    any
}

fn finish_config(any: bool, mut out: Out, ctx: Ctx) -> Out {
    if !any {
        out.status = "missing".into();
        out.code = "config-not-found".into();
    }
    out.finish(ctx)
}

pub fn scan_config_user(env: &Env) -> Out {
    let mut ctx = Ctx::new("opencode:config:user");
    let mut out = Out::new();
    let any = read_config(&[env.home.join(".config/opencode")], "user", "opencode:config:user", "", &mut out, &mut ctx);
    finish_config(any, out, ctx)
}

pub fn scan_config_project(root: &Root) -> Out {
    let mut ctx = Ctx::new("opencode:config:project");
    let mut out = Out::new();
    let dirs = [root.canon.clone(), root.canon.join(".opencode")];
    let any = read_config(&dirs, "project", "opencode:config:project", &root.raw, &mut out, &mut ctx);
    finish_config(any, out, ctx)
}

fn emit_files(base: &Path, mode_for: &dyn Fn(&Path, &mut Ctx) -> Option<Mode>, origin: &str, source: &str, root: &str, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for dir in ["skills"] {
        let c = base.join(dir);
        if let Some(mode) = mode_for(&c, ctx) {
            for f in walk::list_skills(&c, &mode, ctx) {
                let mut r = claude::raw("opencode", "skill", origin, &f.name, source, &c);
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
    }
    for (dir, kind) in [("agents", "agent"), ("agent", "agent"), ("commands", "command"), ("command", "command")] {
        let c = base.join(dir);
        let Some(mode) = mode_for(&c, ctx) else { continue };
        for f in walk::walk_md(&c, &mode, ctx) {
            let mut parts = f.subdirs.clone();
            parts.push(f.stem.clone());
            let name = if kind == "command" { parts.join("/") } else { f.stem.clone() };
            let mut r = claude::raw("opencode", kind, origin, &name, source, &c);
            r.root = root.into();
            if f.escaped {
                r.diagnostics.push("symlink-escape".into());
            } else {
                r.description = read::read_front_matter(&f.path, ctx).description;
                r.file = f.path.to_string_lossy().into_owned();
            }
            rows.push(r);
        }
    }
    for dir in ["plugins", "plugin"] {
        let c = base.join(dir);
        let Some(mode) = mode_for(&c, ctx) else { continue };
        for e in walk::list_dir(&c, ctx) {
            if e.name.starts_with('.') || !std::fs::metadata(&e.path).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let canon = std::fs::canonicalize(&e.path).unwrap_or_else(|_| e.path.clone());
            let stem = e.name.rsplit_once('.').map(|x| x.0).unwrap_or(&e.name);
            let mut r = claude::raw("opencode", "plugin", origin, stem, source, &c);
            r.root = root.into();
            if let Mode::Contained { container, escaped } = &mode {
                if *escaped || !canon.starts_with(container) {
                    r.diagnostics.push("symlink-escape".into());
                }
            }
            rows.push(r);
        }
    }
}

pub fn scan_files_user(env: &Env) -> Out {
    let mut ctx = Ctx::new("opencode:files:user");
    let mut out = Out::new();
    let base = env.home.join(".config/opencode");
    emit_files(&base, &|c, ctx| { ctx.touch(c); Some(Mode::Free) }, "user", "opencode:files:user", "", &mut ctx, &mut out.rows);
    out.finish(ctx)
}

pub fn scan_files_project(root: &Root) -> Out {
    let mut ctx = Ctx::new("opencode:files:project");
    let mut out = Out::new();
    let base = root.canon.join(".opencode");
    let owner = root.canon.clone();
    emit_files(&base, &|c, ctx| walk::project_container(&owner, c, ctx), "project", "opencode:files:project", &root.raw, &mut ctx, &mut out.rows);
    out.finish(ctx)
}
