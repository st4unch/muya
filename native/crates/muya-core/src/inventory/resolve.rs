//! The one pure post-pass (PRD §2.2): raw rows + raw facts of every source -> items with
//! `state` and `rootStates`. Rerun in full whenever any source was rescanned.

use super::claude::strip_slash;
use super::model::{Item, Raw, Warning};
use super::source::{Facts, SourceResult};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

const ORDER: [&str; 7] = ["blocked", "disabled", "overridden", "pending", "unknown", "unreferenced", "active"];

fn rank(s: &str) -> usize {
    ORDER.iter().position(|x| *x == s).unwrap_or(ORDER.len() - 1)
}

fn best<'a>(cands: impl IntoIterator<Item = &'a str>) -> &'a str {
    cands.into_iter().min_by_key(|s| rank(s)).unwrap_or("active")
}

pub struct Resolved {
    pub items: Vec<Item>,
    pub warnings: Vec<Warning>,
    pub policy: bool,
}

struct Levels<'a> {
    managed: Option<&'a Facts>,
    user: Option<&'a Facts>,
    project: HashMap<String, &'a Facts>,
    local: HashMap<String, &'a Facts>,
    config: Option<&'a Facts>,
    managed_mcp: bool,
}

impl<'a> Levels<'a> {
    /// Highest precedence first: managed > local > project > user.
    fn ladder(&self, root: Option<&str>) -> Vec<&'a Facts> {
        let mut v = Vec::new();
        v.extend(self.managed);
        if let Some(r) = root {
            v.extend(self.local.get(strip_slash(r)).copied());
            v.extend(self.project.get(strip_slash(r)).copied());
        }
        v.extend(self.user);
        v
    }
    fn pick<T>(&self, root: Option<&str>, f: impl Fn(&Facts) -> Option<T>) -> Option<T> {
        self.ladder(root).into_iter().find_map(f)
    }
    fn any_level_names_plugin(&self, id: &str) -> bool {
        self.managed.iter().chain(self.user.iter()).chain(self.project.values()).chain(self.local.values())
            .any(|f| f.enabled_plugins.contains_key(id))
    }
    fn project_facts(&self, root: &str) -> Option<&'a super::source::ProjectFacts> {
        self.config.and_then(|c| c.projects.get(strip_slash(root)))
    }
}

struct Ctx<'a> {
    lv: Levels<'a>,
    roots: Vec<String>,
    rows: &'a [&'a Raw],
    plugins: HashMap<String, &'a Raw>,
    installed_by_name: HashMap<String, Vec<&'a Raw>>,
}

impl<'a> Ctx<'a> {
    fn plugin_state(&self, row: &Raw, ctx: Option<&str>) -> &'static str {
        let Some(p) = &row.plugin else { return "active" };
        if row.base == "unknown" {
            return "unknown";
        }
        if p.synced {
            return self.synced_plugin_state(row, ctx);
        }
        match self.lv.pick(ctx, |f| f.enabled_plugins.get(&p.id).copied()) {
            Some(false) => "disabled",
            Some(true) => "active",
            None => {
                if p.catalog == "unreadable" {
                    return "unknown";
                }
                match p.catalog_default.or(p.manifest_default) {
                    Some(false) => "unknown",
                    _ => "active",
                }
            }
        }
    }

    fn synced_plugin_state(&self, row: &Raw, ctx: Option<&str>) -> &'static str {
        let p = row.plugin.as_ref().unwrap();
        let mut c: Vec<&str> = Vec::new();
        if self.lv.pick(ctx, |f| f.sync_plugins) == Some(false) {
            c.push("disabled");
        } else {
            match self.lv.pick(ctx, |f| f.enabled_plugins.get(&p.id).copied()) {
                Some(true) => {}
                Some(false) if !p.required => c.push("disabled"),
                Some(false) => {}
                None => {
                    if p.manifest_default == Some(false) {
                        c.push("unknown");
                    }
                }
            }
        }
        for other in self.installed_by_name.get(&p.name).into_iter().flatten() {
            match self.plugin_state(other, ctx) {
                "active" => c.push("overridden"),
                "unknown" => c.push("unknown"),
                _ => {}
            }
        }
        best(c)
    }

    fn applies_skill(&self, r: &Raw, root: Option<&str>) -> bool {
        match r.origin.as_str() {
            "user" | "managed" => true,
            "project" => root.is_some_and(|x| strip_slash(x) == strip_slash(&r.root)),
            _ => false,
        }
    }

    fn state(&self, r: &Raw, ctx: Option<&str>) -> String {
        let mut c: Vec<&str> = Vec::new();
        match r.base.as_str() {
            "disabled" => c.push("disabled"),
            "unknown" => c.push("unknown"),
            "file-hook" => c.push("unreferenced"),
            _ => {}
        }
        if !r.plugin_key.is_empty() && r.kind != "plugin" {
            if let Some(pr) = self.plugins.get(&r.plugin_key) {
                c.push(self.plugin_state(pr, ctx));
            }
        }
        if r.kind == "plugin" {
            c.push(self.plugin_state(r, ctx));
        }
        if r.tool == "claude" {
            match r.kind.as_str() {
                "mcp" => self.mcp_state(r, ctx, &mut c),
                "skill" | "command" => self.skill_state(r, ctx, &mut c),
                "agent" if r.origin == "project" => {
                    let nearer = self.rows.iter().any(|o| {
                        o.kind == "agent" && o.origin == "project" && o.name == r.name
                            && strip_slash(&o.root) == strip_slash(&r.root) && o.depth < r.depth
                    });
                    if nearer {
                        c.push("overridden");
                    }
                }
                _ => {}
            }
        }
        best(c).to_string()
    }

    fn mcp_state<'b>(&self, r: &Raw, ctx: Option<&str>, c: &mut Vec<&'b str>) {
        if self.lv.managed_mcp && r.origin != "managed" {
            c.push("blocked");
        }
        if !r.plugin_key.is_empty() {
            if let Some(pr) = self.plugins.get(&r.plugin_key) {
                if matches!(pr.plugin.as_ref().map(|p| p.scope.as_str()), Some("project") | Some("local")) {
                    c.push("unknown");
                }
            }
        }
        let name = r.name.as_str();
        match r.origin.as_str() {
            "user" | "plugin" | "managed" => {
                if let Some(x) = ctx {
                    if self.lv.project_facts(x).is_some_and(|p| p.disabled_servers.iter().any(|n| n == name)) {
                        c.push("disabled");
                    }
                }
            }
            "local" => {
                if self.lv.project_facts(&r.root).is_some_and(|p| p.disabled_servers.iter().any(|n| n == name)) {
                    c.push("disabled");
                }
            }
            "project" => {
                let root = ctx.unwrap_or(&r.root);
                let mut enabled = false;
                let mut disabled = false;
                let mut all = false;
                for f in self.lv.ladder(Some(root)) {
                    enabled |= f.enabled_mcpjson.iter().any(|n| n == name);
                    disabled |= f.disabled_mcpjson.iter().any(|n| n == name);
                    all |= f.enable_all == Some(true);
                }
                if let Some(p) = self.lv.project_facts(root) {
                    enabled |= p.enabled_mcpjson.iter().any(|n| n == name);
                    disabled |= p.disabled_mcpjson.iter().any(|n| n == name);
                    all |= p.enable_all == Some(true);
                }
                if disabled {
                    c.push("disabled");
                } else if !(enabled || all) {
                    c.push("pending");
                }
            }
            _ => {}
        }
        if r.plugin_key.is_empty() {
            let my = mcp_rank(&r.origin);
            let beaten = self.rows.iter().any(|o| {
                o.tool == "claude" && o.kind == "mcp" && o.plugin_key.is_empty() && o.name == r.name
                    && mcp_rank(&o.origin) > my
                    && match o.origin.as_str() {
                        "managed" | "user" => true,
                        _ => ctx.is_some_and(|x| strip_slash(x) == strip_slash(&o.root)),
                    }
            });
            if beaten {
                c.push("overridden");
            }
        }
    }

    fn skill_state<'b>(&self, r: &Raw, ctx: Option<&str>, c: &mut Vec<&'b str>) {
        if matches!(r.origin.as_str(), "plugin") {
            return;
        }
        let name = r.name.as_str();
        if r.origin == "synced" {
            if self.lv.pick(ctx, |f| f.sync_skills) == Some(false) {
                c.push("disabled");
                return;
            }
            if let Some(off) = self.lv.pick(ctx, |f| f.skill_overrides.get(name).copied()) {
                if off {
                    c.push("disabled");
                }
                return;
            }
            let short = name.strip_prefix("anthropic-skills:").unwrap_or(name);
            if self.lv.pick(ctx, |f| f.skill_overrides.get(short).copied()) == Some(true) {
                let local = self.rows.iter().any(|o| {
                    o.tool == "claude" && matches!(o.kind.as_str(), "skill" | "command")
                        && o.origin != "synced" && o.origin != "plugin" && o.name == short
                        && self.applies_skill(o, ctx)
                });
                if !local {
                    c.push("unknown");
                }
            }
            return;
        }
        if self.lv.pick(ctx, |f| f.skill_overrides.get(name).copied()) == Some(true) {
            c.push("disabled");
        }
        if r.kind == "command" {
            let shadowed = self.rows.iter().any(|o| {
                o.tool == "claude" && o.kind == "skill" && o.name == r.name && self.applies_skill(o, ctx)
            });
            if shadowed {
                c.push("overridden");
            }
        }
    }
}

fn mcp_rank(origin: &str) -> u8 {
    match origin {
        "managed" => 3,
        "local" => 2,
        "project" => 1,
        _ => 0,
    }
}

fn item_id(r: &Raw) -> String {
    let mut h = Sha256::new();
    for part in [
        &r.tool, &r.kind, &r.origin, &r.root, &r.plugin_id, &r.plugin_scope, &r.name, &r.source_path,
        &r.event, &r.matcher, &r.source_id,
    ] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.update(r.pos.to_le_bytes());
    h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn resolve(roots: &[String], sources: &[&SourceResult]) -> Resolved {
    let mut lv = Levels { managed: None, user: None, project: HashMap::new(), local: HashMap::new(), config: None, managed_mcp: false };
    let mut policy = false;
    let mut raws: Vec<&Raw> = Vec::new();
    for s in sources {
        match s.id.as_str() {
            "claude:settings:managed" => lv.managed = Some(&s.facts),
            "claude:settings:user" => lv.user = Some(&s.facts),
            "claude:settings:project" => {
                lv.project.insert(strip_slash(&s.root).to_string(), &s.facts);
            }
            "claude:settings:local" => {
                lv.local.insert(strip_slash(&s.root).to_string(), &s.facts);
            }
            "claude:config" => lv.config = Some(&s.facts),
            "claude:mcp:managed" => lv.managed_mcp |= s.facts.present,
            _ => {}
        }
        if s.id.starts_with("claude:settings:") {
            policy |= s.facts.policy;
        }
        raws.extend(s.rows.iter());
    }
    // A hook file that some handler names is not a separate row.
    let referenced: HashSet<&str> = raws.iter()
        .filter(|r| r.kind == "hook" && r.base != "file-hook" && !r.script_path.is_empty())
        .map(|r| r.script_path.as_str())
        .collect();
    // A per-root Codex reply only adds the servers the global reply lacks (PRD D18).
    let global_codex: HashSet<&str> = raws.iter()
        .filter(|r| r.source_id == "codex:mcp:global")
        .map(|r| r.name.as_str())
        .collect();
    let rows: Vec<&Raw> = raws.iter().copied()
        .filter(|r| !(r.base == "file-hook" && !r.script_path.is_empty() && referenced.contains(r.script_path.as_str())))
        .filter(|r| !(r.source_id == "codex:mcp:root" && global_codex.contains(r.name.as_str())))
        .collect();
    let plugins: HashMap<String, &Raw> = rows.iter().filter(|r| r.kind == "plugin").map(|r| (r.plugin_key.clone(), *r)).collect();
    let mut installed_by_name: HashMap<String, Vec<&Raw>> = HashMap::new();
    for r in rows.iter().filter(|r| r.kind == "plugin") {
        if let Some(p) = r.plugin.as_ref().filter(|p| !p.synced) {
            installed_by_name.entry(p.name.clone()).or_default().push(r);
        }
    }
    let cx = Ctx { lv, roots: roots.to_vec(), rows: &rows, plugins, installed_by_name };

    let mut warnings = Vec::new();
    let mut warned: HashSet<String> = HashSet::new();
    for r in rows.iter().filter(|r| r.kind == "plugin") {
        if let Some(p) = r.plugin.as_ref().filter(|p| p.catalog == "unreadable" && !p.synced) {
            if !cx.lv.any_level_names_plugin(&p.id) && warned.insert(p.marketplace.clone()) {
                warnings.push(Warning { code: "catalog-unreadable".into(), path: p.marketplace.clone(), source: "claude:plugins".into() });
            }
        }
    }

    let mut items: Vec<Item> = Vec::with_capacity(rows.len());
    for r in &rows {
        let own = if r.root.is_empty() { None } else { Some(r.root.as_str()) };
        let state = cx.state(r, own);
        let mut root_states = BTreeMap::new();
        if r.root.is_empty() {
            for x in &cx.roots {
                let s = cx.state(r, Some(x));
                if s != state {
                    root_states.insert(x.clone(), s);
                }
            }
        }
        let state = if r.base == "file-hook" { "unreferenced".to_string() } else { state };
        items.push(Item {
            id: item_id(r),
            tool: r.tool.clone(),
            kind: r.kind.clone(),
            name: r.name.clone(),
            origin: r.origin.clone(),
            plugin_id: r.plugin_id.clone(),
            root: r.root.clone(),
            state,
            root_states,
            stale: r.stale,
            source_id: r.source_id.clone(),
            source_path: r.source_path.clone(),
            transport: r.transport.clone(),
            command: r.command.clone(),
            url_host: r.url_host.clone(),
            event: r.event.clone(),
            matcher: r.matcher.clone(),
            handler_type: r.handler_type.clone(),
            script: r.script.clone(),
            mcp_server: r.mcp_server.clone(),
            mcp_tool: r.mcp_tool.clone(),
            plugin_scope: r.plugin_scope.clone(),
            diagnostics: r.diagnostics.clone(),
            file: r.file.clone(),
            description: r.description.clone(),
        });
    }
    items.sort_by(|a, b| {
        (&a.tool, &a.kind, &a.name, &a.root, &a.origin, &a.source_path, &a.event, &a.matcher)
            .cmp(&(&b.tool, &b.kind, &b.name, &b.root, &b.origin, &b.source_path, &b.event, &b.matcher))
    });
    let mut seen: HashMap<String, u32> = HashMap::new();
    for it in &mut items {
        let n = seen.entry(it.id.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            it.id = format!("{}-{}", it.id, n);
        }
    }
    Resolved { items, warnings, policy }
}
