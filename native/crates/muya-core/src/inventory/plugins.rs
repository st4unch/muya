//! Claude plugins: installed (installPath is the only authority, PRD D8) and synced from
//! claude.ai (one authority file per bucket, PRD D23).

use super::claude::{self, Env, Group, HookSite, Hooks, McpEntry, McpMap};
use super::lenient::{LBool, LNum, LStr, Present};
use super::model::{PluginRaw, Raw};
use super::names::{self, HookBase};
use super::read::{self, Ctx};
use super::source::Out;
use super::tol::{Poly, Tol};
use super::walk;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Record {
    scope: LStr,
    #[serde(rename = "installPath")]
    install_path: LStr,
    #[serde(rename = "projectPath")]
    project_path: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Installed {
    version: LNum,
    plugins: Option<BTreeMap<String, Tol<Vec<Tol<Record>>>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Marketplace {
    #[serde(rename = "installLocation")]
    install_location: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CatalogEntry {
    name: LStr,
    #[serde(rename = "defaultEnabled")]
    default_enabled: LBool,
    skills: Present,
    commands: Present,
    agents: Present,
    hooks: Present,
    #[serde(rename = "mcpServers")]
    mcp_servers: Present,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Catalog {
    plugins: Option<Vec<Tol<CatalogEntry>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CmdEntry {
    description: LStr,
    source: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Manifest {
    name: LStr,
    #[serde(rename = "defaultEnabled")]
    default_enabled: LBool,
    #[serde(rename = "mcpServers")]
    mcp_servers: Poly<Tol<McpEntry>>,
    hooks: Poly<Tol<Vec<Tol<Group>>>>,
    skills: Poly<Present>,
    commands: Poly<Tol<CmdEntry>>,
    agents: Poly<Present>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct McpFile {
    #[serde(rename = "mcpServers")]
    mcp_servers: Option<McpMap>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HooksFile {
    hooks: Option<Hooks>,
}

#[derive(Default, Clone, Copy)]
struct Suppress {
    skills: bool,
    commands: bool,
    agents: bool,
    hooks: bool,
    mcp: bool,
}

struct Plug<'a> {
    name: &'a str,
    id: &'a str,
    key: &'a str,
    scope: &'a str,
    root: &'a str,
    source: &'a str,
}

fn comp(p: &Plug, kind: &str, name: &str, dir: &Path) -> Raw {
    let mut r = claude::raw("claude", kind, "plugin", name, p.source, dir);
    r.plugin_id = p.id.into();
    r.plugin_key = p.key.into();
    r.plugin_scope = p.scope.into();
    r.root = p.root.into();
    r
}

/// A manifest path that stays inside the plugin, canonical; else `path-escape`.
fn inside(dir: &Path, rel: &str, ctx: &mut Ctx) -> Option<PathBuf> {
    let joined = dir.join(rel.trim_start_matches("./"));
    ctx.touch(&joined);
    let canon = std::fs::canonicalize(&joined).ok()?;
    if canon.starts_with(dir) {
        Some(canon)
    } else {
        ctx.warn("path-escape", &joined);
        None
    }
}

fn is_bundle(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let end = lower.split(['?', '#']).next().unwrap_or("");
    end.ends_with(".mcpb") || end.ends_with(".dxt")
}

fn bundle_name(s: &str) -> String {
    let path = reqwest::Url::parse(s)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| s.to_string());
    let last = path.rsplit('/').next().unwrap_or("");
    let stem = last.rsplit_once('.').map(|x| x.0).unwrap_or(last);
    names::safe_basename(stem)
}

fn read_mcp_file(path: &Path, ctx: &mut Ctx) -> Option<McpMap> {
    let f: McpFile = read::read_json(path, false, ctx)?;
    if f.mcp_servers.is_none() {
        ctx.warn("container-missing", path);
    }
    f.mcp_servers
}

fn collect_mcp(poly: &Poly<Tol<McpEntry>>, dir: &Path, ctx: &mut Ctx, out: &mut Vec<(String, Option<McpEntry>, bool)>) {
    match poly {
        Poly::None => {}
        Poly::Path(p) if is_bundle(p) => out.push((bundle_name(p), None, true)),
        Poly::Path(p) => {
            if let Some(f) = inside(dir, p, ctx) {
                if is_bundle(&f.to_string_lossy()) {
                    out.push((bundle_name(&f.to_string_lossy()), None, true));
                } else if let Some(map) = read_mcp_file(&f, ctx) {
                    out.extend(map.into_iter().map(|(n, e)| (n, Some(e.0), false)));
                }
            }
        }
        Poly::Map(entries) => {
            for (n, e) in entries {
                out.push((n.clone(), Some(clone_entry(&e.0)), false));
            }
        }
        Poly::List(items) => items.iter().for_each(|i| collect_mcp(i, dir, ctx, out)),
    }
}

fn clone_entry(e: &McpEntry) -> McpEntry {
    McpEntry {
        typ: e.typ.clone(),
        command: e.command.clone(),
        url: e.url.clone(),
        disabled: e.disabled.clone(),
        enabled: e.enabled.clone(),
    }
}

fn collect_hooks(poly: &Poly<Tol<Vec<Tol<Group>>>>, dir: &Path, ctx: &mut Ctx, out: &mut Vec<Hooks>) {
    match poly {
        Poly::None => {}
        Poly::Path(p) => {
            if let Some(f) = inside(dir, p, ctx) {
                if let Some(h) = read::read_json::<HooksFile>(&f, false, ctx).and_then(|h| h.hooks) {
                    out.push(h);
                }
            }
        }
        Poly::Map(entries) => {
            let mut h = Hooks::new();
            for (event, groups) in entries {
                h.insert(event.clone(), Tol(groups.0.iter().map(|g| Tol(Group { matcher: g.0.matcher.clone(), hooks: Tol(g.0.hooks.0.iter().map(|x| Tol(clone_handler(&x.0))).collect()) })).collect()));
            }
            out.push(h);
        }
        Poly::List(items) => items.iter().for_each(|i| collect_hooks(i, dir, ctx, out)),
    }
}

fn clone_handler(h: &claude::Handler) -> claude::Handler {
    claude::Handler {
        typ: h.typ.clone(),
        command: h.command.clone(),
        args: h.args.clone(),
        url: h.url.clone(),
        server: h.server.clone(),
        tool: h.tool.clone(),
    }
}

fn paths_of<T>(poly: &Poly<T>, out: &mut Vec<String>) {
    match poly {
        Poly::Path(p) => out.push(p.clone()),
        Poly::List(items) => items.iter().for_each(|i| paths_of(i, out)),
        _ => {}
    }
}

fn command_map<'a>(poly: &'a Poly<Tol<CmdEntry>>, out: &mut Vec<(&'a str, &'a CmdEntry)>) {
    match poly {
        Poly::Map(entries) => out.extend(entries.iter().map(|(k, v)| (k.as_str(), &v.0))),
        Poly::List(items) => items.iter().for_each(|i| command_map(i, out)),
        _ => {}
    }
}

fn has_skill_file(dir: &Path, ctx: &mut Ctx) -> Option<PathBuf> {
    walk::list_dir(dir, ctx)
        .into_iter()
        .find(|e| e.name.eq_ignore_ascii_case("SKILL.md") && e.path.is_file())
        .map(|e| e.path)
}

fn skill_row(p: &Plug, f: &walk::SkillFound, ctx: &mut Ctx) -> Raw {
    let mut r = comp(p, "skill", &f.name, &f.dir);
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
    r
}

/// The components of one plugin directory (`dir` is canonical).
fn components(p: &Plug, dir: &Path, manifest: &Manifest, skip: Suppress, home: &Path, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    let contained = |c: &Path, ctx: &mut Ctx| walk::project_container(dir, c, ctx);
    if !skip.mcp {
        let mut servers = Vec::new();
        if let Some(map) = read_mcp_file(&dir.join(".mcp.json"), ctx) {
            servers.extend(map.into_iter().map(|(n, e)| (n, Some(e.0), false)));
        }
        collect_mcp(&manifest.mcp_servers, dir, ctx, &mut servers);
        let mut seen: Vec<(String, Option<McpEntry>, bool)> = Vec::new();
        for s in servers {
            match seen.iter_mut().find(|x| x.0 == s.0) {
                Some(slot) => *slot = s,
                None => seen.push(s),
            }
        }
        for (name, entry, bundle) in seen {
            let mut r = comp(p, "mcp", &format!("plugin:{}:{}", p.name, name), dir);
            r.mcp_server = name;
            match (entry, bundle) {
                (_, true) => r.transport = "bundle".into(),
                (Some(e), _) => claude::fill_mcp(&mut r, &e),
                _ => {}
            }
            rows.push(r);
        }
    }
    if !skip.hooks {
        let mut all = Vec::new();
        if let Some(h) = read::read_json::<HooksFile>(&dir.join("hooks/hooks.json"), false, ctx).and_then(|h| h.hooks) {
            all.push(h);
        }
        collect_hooks(&manifest.hooks, dir, ctx, &mut all);
        let base = HookBase { home: home.to_path_buf(), project: None, plugin: Some(dir.to_path_buf()) };
        let site = HookSite { tool: "claude", origin: "plugin", source: p.source, path: dir, root: p.root, base: &base, plugin_id: p.id, plugin_key: p.key, plugin_scope: p.scope };
        for h in &all {
            claude::hook_rows(h, &site, ctx, rows);
        }
    }
    if !skip.skills {
        let mut paths = Vec::new();
        paths_of(&manifest.skills, &mut paths);
        let mut found: Vec<walk::SkillFound> = Vec::new();
        let default_dir = dir.join("skills");
        let has_default = default_dir.is_dir();
        ctx.touch(&default_dir);
        if has_default {
            if let Some(m) = contained(&default_dir, ctx) {
                found.extend(walk::list_skills(&default_dir, &m, ctx));
            }
        }
        for rel in &paths {
            let Some(target) = inside(dir, rel, ctx) else { continue };
            if let Some(file) = has_skill_file(&target, ctx) {
                let name = if target == dir { p.name.to_string() } else { target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
                found.push(walk::SkillFound { name, dir: target.clone(), file: Some(file.clone()), case_diag: file.file_name().is_some_and(|n| n != "SKILL.md"), escaped: false, skills_dir_plugin: false });
            } else if let Some(m) = contained(&target, ctx) {
                found.extend(walk::list_skills(&target, &m, ctx));
            }
        }
        if !has_default && paths.is_empty() && manifest.skills.is_none() {
            if let Some(file) = has_skill_file(dir, ctx) {
                found.push(walk::SkillFound { name: p.name.to_string(), dir: dir.to_path_buf(), file: Some(file.clone()), case_diag: file.file_name().is_some_and(|n| n != "SKILL.md"), escaped: false, skills_dir_plugin: false });
            }
        }
        let mut seen = std::collections::HashSet::new();
        for f in found {
            if seen.insert((f.name.clone(), f.dir.clone())) {
                rows.push(skill_row(p, &f, ctx));
            }
        }
    }
    if !skip.commands {
        let mut paths = Vec::new();
        paths_of(&manifest.commands, &mut paths);
        let mut map = Vec::new();
        command_map(&manifest.commands, &mut map);
        for (key, entry) in map {
            let mut r = comp(p, "command", &format!("{}:{}", p.name, key), dir);
            r.description = entry.description.0.clone().unwrap_or_default().chars().take(200).collect();
            if let Some(src) = entry.source.0.as_deref() {
                if let Some(f) = inside(dir, src, ctx).filter(|f| f.is_file()) {
                    r.file = f.to_string_lossy().into_owned();
                }
            }
            rows.push(r);
        }
        let dirs: Vec<PathBuf> = if manifest.commands.is_none() {
            vec![dir.join("commands")]
        } else {
            paths.iter().filter_map(|rel| inside(dir, rel, ctx)).collect()
        };
        md_components(p, dir, &dirs, "command", ctx, rows);
    }
    if !skip.agents {
        let mut paths = Vec::new();
        paths_of(&manifest.agents, &mut paths);
        let dirs: Vec<PathBuf> = if manifest.agents.is_none() {
            vec![dir.join("agents")]
        } else {
            paths.iter().filter_map(|rel| inside(dir, rel, ctx)).collect()
        };
        md_components(p, dir, &dirs, "agent", ctx, rows);
    }
}

fn md_components(p: &Plug, owner: &Path, targets: &[PathBuf], kind: &str, ctx: &mut Ctx, rows: &mut Vec<Raw>) {
    for t in targets {
        ctx.touch(t);
        let files: Vec<walk::MdFound> = if t.is_file() {
            let stem = t.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            vec![walk::MdFound { subdirs: Vec::new(), stem, path: t.clone(), escaped: false }]
        } else {
            match walk::project_container(owner, t, ctx) {
                Some(mode) => walk::walk_md(t, &mode, ctx),
                None => continue,
            }
        };
        for f in files {
            let mut parts = f.subdirs.clone();
            parts.push(f.stem.clone());
            let name = if kind == "command" { format!("{}:{}", p.name, parts.join(":")) } else { f.stem.clone() };
            let mut r = comp(p, kind, &name, t);
            if f.escaped {
                r.diagnostics.push("symlink-escape".into());
            } else {
                let fm = read::read_front_matter(&f.path, ctx);
                r.description = fm.description;
                r.file = f.path.to_string_lossy().into_owned();
            }
            rows.push(r);
        }
    }
}

fn read_manifest(dir: &Path, ctx: &mut Ctx) -> Manifest {
    let path = dir.join(".claude-plugin/plugin.json");
    read::read_json::<Manifest>(&path, false, ctx).unwrap_or_default()
}

fn plugin_name(manifest: &Manifest, fallback: &str) -> String {
    manifest
        .name
        .0
        .as_deref()
        .map(names::safe_basename)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn scan_installed(env: &Env) -> Out {
    let dir = env.home.join(".claude/plugins");
    let path = dir.join("installed_plugins.json");
    let mut ctx = Ctx::new("claude:plugins");
    let mut out = Out::new();
    ctx.touch(&dir.join("known_marketplaces_claudeai.json"));
    let file: Option<Installed> = read::read_json(&path, false, &mut ctx);
    out.status = if file.is_some() { "ok" } else if path.exists() { "partial" } else { "missing" }.into();
    let Some(file) = file else { return out.finish(ctx) };
    if file.version.0.is_some_and(|v| v != 2) {
        ctx.warn("unknown-format-version", &path);
    }
    let known: Option<BTreeMap<String, Tol<Marketplace>>> =
        read::read_json(&dir.join("known_marketplaces.json"), false, &mut ctx);
    let known = known.unwrap_or_default();
    let mut catalogs: BTreeMap<String, Option<Catalog>> = BTreeMap::new();
    let mut flagged: Vec<String> = Vec::new();
    for (id, records) in file.plugins.unwrap_or_default() {
        let records = &records.0;
        let has_global = records.iter().any(|r| matches!(r.0.scope.0.as_deref(), Some("user") | Some("managed")));
        let market = id.split_once('@').map(|x| x.1).unwrap_or("").to_string();
        for rec in records {
            let rec = &rec.0;
            let scope = rec.scope.0.clone().unwrap_or_else(|| "user".into());
            let project = rec.project_path.0.as_deref().map(claude::strip_slash).unwrap_or("").to_string();
            if has_global && matches!(scope.as_str(), "project" | "local") {
                continue;
            }
            let key = format!("{id}|{scope}|{project}");
            let fallback_name = id.split('@').next().unwrap_or(&id).to_string();
            let install = rec.install_path.0.clone().unwrap_or_default();
            let mut plugin = PluginRaw { key: key.clone(), id: id.clone(), scope: scope.clone(), project: project.clone(), marketplace: market.clone(), install_path: install.clone(), ..PluginRaw::default() };
            let mut manifest = Manifest::default();
            let mut canon: Option<PathBuf> = None;
            if !install.is_empty() {
                let p = PathBuf::from(&install);
                ctx.touch(&p);
                match std::fs::canonicalize(&p) {
                    Ok(c) if c.starts_with(&env.plugins) => canon = Some(c),
                    Ok(_) => ctx.warn("path-escape", &p),
                    Err(_) => ctx.warn("install-missing", &p),
                }
            } else {
                ctx.warn("install-missing", &path);
            }
            if let Some(c) = &canon {
                manifest = read_manifest(c, &mut ctx);
            }
            plugin.name = plugin_name(&manifest, &fallback_name);
            plugin.manifest_default = manifest.default_enabled.0;
            let mut skip = Suppress::default();
            let cat = catalogs.entry(market.clone()).or_insert_with(|| load_catalog(env, &known, &market, &mut ctx));
            match cat {
                None => {
                    plugin.catalog = "unreadable".into();
                    flagged.push(market.clone());
                }
                Some(c) => {
                    plugin.catalog = "ok".into();
                    let entry = c.plugins.iter().flatten().map(|e| &e.0).find(|e| e.name.0.as_deref() == Some(&fallback_name));
                    if let Some(e) = entry {
                        plugin.catalog_default = e.default_enabled.0;
                        skip = Suppress { skills: e.skills.0, commands: e.commands.0, agents: e.agents.0, hooks: e.hooks.0, mcp: e.mcp_servers.0 };
                    }
                }
            }
            let origin = match scope.as_str() { "managed" => "managed", "project" => "project", "local" => "local", _ => "user" };
            let mut row = claude::raw("claude", "plugin", origin, &plugin.name, "claude:plugins", &path);
            row.plugin_id = id.clone();
            row.plugin_key = key.clone();
            row.plugin_scope = scope.clone();
            row.root = project.clone();
            if skip.skills || skip.commands || skip.agents || skip.hooks || skip.mcp {
                row.diagnostics.push("marketplace-entry-components".into());
            }
            let p = Plug { name: &plugin.name, id: &id, key: &key, scope: &scope, root: &project, source: "claude:plugins" };
            if let Some(c) = &canon {
                components(&p, c, &manifest, skip, &env.home, &mut ctx, &mut out.rows);
            }
            row.plugin = Some(plugin);
            out.rows.push(row);
        }
    }
    out.finish(ctx)
}

fn load_catalog(env: &Env, known: &BTreeMap<String, Tol<Marketplace>>, market: &str, ctx: &mut Ctx) -> Option<Catalog> {
    let loc = known.get(market)?.0.install_location.0.clone()?;
    let loc = PathBuf::from(loc);
    let canon = std::fs::canonicalize(&loc).ok().filter(|c| c.starts_with(&env.plugins));
    let file = loc.join(".claude-plugin/marketplace.json");
    ctx.touch(&file);
    let canon = canon?;
    let mut local = Ctx::new("");
    let c = read::read_json::<Catalog>(&canon.join(".claude-plugin/marketplace.json"), false, &mut local);
    ctx.touched.extend(local.touched);
    c
}

// ---- synced from claude.ai -------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct SyncPlugin {
    name: LStr,
    generation: LNum,
    #[serde(rename = "installationPreference")]
    preference: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SyncSkill {
    name: LStr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct BucketManifest {
    plugins: Option<Vec<Tol<SyncPlugin>>>,
    skills: Option<Vec<Tol<SyncSkill>>>,
}

enum Live {
    One(PathBuf),
    Unknown(Vec<PathBuf>),
}

fn single_segment(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\\') && !n.contains('\0')
}

fn live_bucket(synced: &Path, ctx: &mut Ctx) -> Live {
    let entries = walk::list_dir(synced, ctx);
    let buckets: Vec<PathBuf> = entries
        .iter()
        .filter(|e| !e.name.starts_with('.') && std::fs::metadata(&e.path).is_ok_and(|m| m.is_dir()))
        .map(|e| e.path.clone())
        .collect();
    if buckets.len() <= 1 {
        return match buckets.into_iter().next() {
            Some(b) => Live::One(b),
            None => Live::Unknown(Vec::new()),
        };
    }
    let markers: Vec<&str> = entries.iter().filter_map(|e| e.name.strip_prefix(".bucket-")).collect();
    if markers.len() == 1 {
        if let Some(b) = buckets.iter().find(|b| b.file_name().is_some_and(|n| n.to_string_lossy() == markers[0])) {
            return Live::One(b.clone());
        }
    }
    Live::Unknown(buckets)
}

fn read_bucket_manifest(bucket: &Path, ctx: &mut Ctx) -> Option<BucketManifest> {
    let mut local = Ctx::new("");
    let m = read::read_json::<BucketManifest>(&bucket.join("manifest.json"), false, &mut local);
    ctx.touched.extend(local.touched);
    m
}

fn finish_synced(mut out: Out, ctx: Ctx, layout_unknown: bool) -> Out {
    if layout_unknown {
        out.status = "partial".into();
        out.code = "synced-layout-unknown".into();
    }
    out.finish(ctx)
}

pub fn scan_synced_plugins(env: &Env) -> Out {
    let synced = env.home.join(".claude/plugins/synced");
    let mut ctx = Ctx::new("claude:plugins:synced");
    let mut out = Out::new();
    ctx.touch(&synced);
    if !synced.is_dir() {
        out.status = "missing".into();
        return out.finish(ctx);
    }
    let synced_canon = std::fs::canonicalize(&synced).unwrap_or(synced.clone());
    let (buckets, mut unknown) = match live_bucket(&synced, &mut ctx) {
        Live::One(b) => (vec![b], false),
        Live::Unknown(bs) => (bs, true),
    };
    let mut entries: Vec<(String, Option<i64>, bool, PathBuf)> = Vec::new();
    for b in &buckets {
        match read_bucket_manifest(b, &mut ctx).and_then(|m| m.plugins) {
            Some(list) => {
                for e in list.iter().map(|x| &x.0) {
                    let Some(name) = e.name.0.clone().filter(|n| single_segment(n)) else { continue };
                    entries.push((name, e.generation.0, e.preference.0.as_deref() == Some("required"), b.clone()));
                }
            }
            None => {
                unknown = true;
                for e in walk::list_dir(b, &mut ctx) {
                    if !e.name.starts_with('.') && !e.name.contains("~g") && e.path.is_dir() {
                        entries.push((e.name, None, false, b.clone()));
                    }
                }
            }
        }
    }
    for (name, generation, required, bucket) in entries {
        let folder = match generation {
            Some(g) => format!("{name}~g{g}"),
            None => name.clone(),
        };
        let live = bucket.join(&folder);
        ctx.touch(&live);
        let canon = std::fs::canonicalize(&live).ok().filter(|c| c.starts_with(&synced_canon));
        let id = format!("{name}@synced");
        let key = format!("{id}||");
        let manifest = canon.as_ref().map(|c| read_manifest(c, &mut ctx)).unwrap_or_default();
        let pname = plugin_name(&manifest, &name);
        let mut row = claude::raw("claude", "plugin", "synced", &pname, "claude:plugins:synced", &synced);
        row.plugin_id = id.clone();
        row.plugin_key = key.clone();
        if unknown {
            row.base = "unknown".into();
        }
        row.plugin = Some(PluginRaw {
            key: key.clone(),
            id: id.clone(),
            name: pname.clone(),
            synced: true,
            required,
            manifest_default: manifest.default_enabled.0,
            install_path: canon.as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default(),
            ..PluginRaw::default()
        });
        match &canon {
            Some(c) => {
                let p = Plug { name: &pname, id: &id, key: &key, scope: "", root: "", source: "claude:plugins:synced" };
                components(&p, c, &manifest, Suppress::default(), &env.home, &mut ctx, &mut out.rows);
            }
            None => ctx.warn("install-missing", &live),
        }
        out.rows.push(row);
    }
    if unknown {
        for r in &mut out.rows {
            r.base = "unknown".into();
        }
    }
    finish_synced(out, ctx, unknown)
}

pub fn scan_synced_skills(env: &Env) -> Out {
    let synced = env.home.join(".claude/skills/synced");
    let mut ctx = Ctx::new("claude:skills:synced");
    let mut out = Out::new();
    ctx.touch(&synced);
    if !synced.is_dir() {
        out.status = "missing".into();
        return out.finish(ctx);
    }
    let synced_canon = std::fs::canonicalize(&synced).unwrap_or(synced.clone());
    let (buckets, mut unknown) = match live_bucket(&synced, &mut ctx) {
        Live::One(b) => (vec![b], false),
        Live::Unknown(bs) => (bs, true),
    };
    let mut names: Vec<(String, PathBuf)> = Vec::new();
    for b in &buckets {
        match read_bucket_manifest(b, &mut ctx).and_then(|m| m.skills) {
            Some(list) => {
                for e in list.iter().map(|x| &x.0) {
                    if let Some(n) = e.name.0.clone().filter(|n| single_segment(n)) {
                        names.push((n, b.clone()));
                    }
                }
            }
            None => {
                unknown = true;
                for e in walk::list_dir(b, &mut ctx) {
                    if !e.name.starts_with('.') && e.path.is_dir() {
                        names.push((e.name, b.clone()));
                    }
                }
            }
        }
    }
    for (name, bucket) in names {
        let dir = bucket.join(&name);
        ctx.touch(&dir);
        let Some(canon) = std::fs::canonicalize(&dir).ok().filter(|c| c.starts_with(&synced_canon)) else { continue };
        let Some(file) = has_skill_file(&canon, &mut ctx) else { continue };
        let item = format!("anthropic-skills:{name}");
        let mut r = claude::raw("claude", "skill", "synced", &item, "claude:skills:synced", &synced);
        r.description = read::read_front_matter(&file, &mut ctx).description;
        r.file = file.to_string_lossy().into_owned();
        if file.file_name().is_some_and(|n| n != "SKILL.md") {
            r.diagnostics.push("skill-file-case".into());
        }
        if unknown {
            r.base = "unknown".into();
        }
        out.rows.push(r);
    }
    finish_synced(out, ctx, unknown)
}
