//! The scan entry point: source scheduling, stat fingerprints (PRD D4), the cache, the
//! generation counter (D27) and the call into the pure resolution pass.

use super::claude::{self, Env, Root};
use super::codex_src::{self, Headers};
use super::model::{Item, Raw, Snapshot, SourceStatus, ToolStatus, Warning, VERSION};
use super::opencode_src;
use super::plugins;
use super::read::Ctx;
use super::resolve;
use super::source::{Out, SourceResult};
use super::tools::{CliResult, CliRunner, Outcome, ProcessRunner, Resolution, Resolver, ResolverConfig};
use super::walk::stat_sig;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TOOLS: [&str; 3] = ["claude", "codex", "opencode"];
const MANAGED_DIR: &str = "/Library/Application Support/ClaudeCode";

#[derive(Clone, Debug)]
pub struct Limits {
    pub cli_timeout: Duration,
    pub cli_budget: Duration,
    pub cli_concurrency: usize,
    pub scan_budget: Duration,
    pub max_roots: usize,
    pub max_codex_roots: usize,
    pub max_items: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            cli_timeout: Duration::from_secs(4),
            cli_budget: Duration::from_secs(20),
            cli_concurrency: 2,
            scan_budget: Duration::from_secs(30),
            max_roots: 64,
            max_codex_roots: 16,
            max_items: 20_000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub home: PathBuf,
    pub managed: PathBuf,
    pub limits: Limits,
    pub resolver: ResolverConfig,
    /// Test seam: the named source id panics (PRD R10 isolation).
    #[cfg(any(test, feature = "test-hooks"))]
    pub panic_source: Option<String>,
}

impl Config {
    pub fn new(home: PathBuf, managed: PathBuf, resolver: ResolverConfig) -> Config {
        Config {
            home,
            managed,
            limits: Limits::default(),
            resolver,
            #[cfg(any(test, feature = "test-hooks"))]
            panic_source: None,
        }
    }

    /// HOME and the daemon's environment. The managed directory is replaced only in a
    /// test-hooks build.
    pub fn from_env() -> Option<Config> {
        let home = PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty())?);
        #[allow(unused_mut)]
        let mut managed = PathBuf::from(MANAGED_DIR);
        #[cfg(feature = "test-hooks")]
        if let Some(dir) = std::env::var_os("MUYA_TEST_MANAGED_DIR") {
            managed = PathBuf::from(dir);
        }
        let resolver = ResolverConfig::from_env(&home);
        Some(Config::new(home, managed, resolver))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct ToolEntry {
    tool: String,
    fingerprint: String,
    installed: bool,
    version: String,
    lookup: String,
    path: String,
    scanned_at: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Cache {
    version: u32,
    generation: u64,
    roots: Vec<String>,
    snapshot: Option<Snapshot>,
    sources: Vec<SourceResult>,
    tools: Vec<ToolEntry>,
}

#[derive(Debug, Default, Clone)]
pub struct ScanReport {
    /// (source id, root) of every source scanned in this run, `tools` included.
    pub rescanned: Vec<(String, String)>,
    /// Calls made through the CLI runner.
    pub cli_calls: usize,
    pub generation: u64,
    /// `generation` went up: the app must be told.
    pub changed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Revalidate,
    Refresh,
}

pub struct Scanner {
    cfg: Config,
    runner: Arc<dyn CliRunner>,
    resolver: Resolver,
    sources: BTreeMap<String, SourceResult>,
    tools: BTreeMap<String, ToolEntry>,
    roots: Vec<String>,
    generation: u64,
    snapshot: Option<Snapshot>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn key(id: &str, root: &str) -> String {
    format!("{id}|{root}")
}

fn mk_root(raw: &str) -> Root {
    Root { raw: raw.to_string(), canon: std::fs::canonicalize(raw).unwrap_or_else(|_| PathBuf::from(raw)) }
}

fn retryable(r: &SourceResult) -> bool {
    matches!(r.code.as_str(), "timeout" | "budget-exhausted" | "cli-failed" | "scanner-panic")
        || r.warnings.iter().any(|w| w.code == "unreadable")
}

const GLOBAL_PLAIN: [&str; 12] = [
    "claude:config", "claude:settings:user", "claude:settings:managed", "claude:mcp:managed",
    "claude:files:user", "claude:files:managed", "claude:plugins", "claude:plugins:synced",
    "claude:skills:synced", "codex:files:user", "opencode:config:user", "opencode:files:user",
];
const ROOT_PLAIN: [&str; 8] = [
    "claude:settings:project", "claude:settings:local", "claude:mcp:project", "claude:files:project",
    "codex:files:project", "opencode:config:project", "opencode:files:project", "codex:config.toml",
];

enum JobEnd {
    Done(CliResult),
    Skipped,
}

struct Job {
    id: &'static str,
    root: String,
    bin: PathBuf,
    args: Vec<&'static str>,
    cwd: PathBuf,
}

impl Scanner {
    pub fn new(cfg: Config, runner: Arc<dyn CliRunner>) -> Scanner {
        let resolver = Resolver::new(cfg.resolver.clone());
        Scanner { cfg, runner, resolver, sources: BTreeMap::new(), tools: BTreeMap::new(), roots: Vec::new(), generation: 0, snapshot: None }
    }

    /// The production runner: real processes with the configured CLI timeout.
    pub fn with_process_runner(cfg: Config) -> Scanner {
        let runner = Arc::new(ProcessRunner { timeout: cfg.limits.cli_timeout });
        Scanner::new(cfg, runner)
    }

    /// Rebuild from a cache file body. A newer version or a corrupt body is an error and the
    /// caller keeps the file as it is.
    pub fn from_cache(cfg: Config, runner: Arc<dyn CliRunner>, body: &str) -> Result<Scanner, String> {
        let mut cache: Cache = serde_json::from_str(body).map_err(|_| "corrupt".to_string())?;
        if cache.version != VERSION {
            return Err("version".into());
        }
        // Older cached hook rows did not have safe display paths. Scan their sources again.
        for source in &mut cache.sources {
            for row in source.rows.iter_mut().filter(|r| r.kind == "hook") {
                row.matcher = super::names::hook_text(&row.matcher, 200);
                if row.command.is_empty() && (row.handler_type == "command" || !row.script_path.is_empty()) {
                    source.fingerprint.clear();
                }
            }
        }
        if let Some(snapshot) = &mut cache.snapshot {
            for item in snapshot.items.iter_mut().filter(|i| i.kind == "hook") {
                item.matcher = super::names::hook_text(&item.matcher, 200);
            }
        }
        let mut s = Scanner::new(cfg, runner);
        s.generation = cache.generation;
        s.roots = cache.roots;
        s.snapshot = cache.snapshot;
        s.sources = cache.sources.into_iter().map(|r| (r.key(), r)).collect();
        s.tools = cache.tools.into_iter().map(|t| (t.tool.clone(), t)).collect();
        Ok(s)
    }

    pub fn to_cache(&self) -> String {
        let cache = Cache {
            version: VERSION,
            generation: self.generation,
            roots: self.roots.clone(),
            snapshot: self.snapshot.clone(),
            sources: self.sources.values().cloned().collect(),
            tools: self.tools.values().cloned().collect(),
        };
        serde_json::to_string(&cache).unwrap_or_default()
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }
    pub fn source(&self, id: &str, root: &str) -> Option<&SourceResult> {
        self.sources.get(&key(id, root))
    }

    /// Revalidate against the stat fingerprints. `roots` is `None` until the app has pushed its
    /// list: nothing root-scoped is rescanned or dropped then.
    pub fn revalidate(&mut self, roots: Option<&[String]>) -> ScanReport {
        self.run(Mode::Revalidate, roots)
    }

    /// A manual Refresh: every source is scanned, the generation goes up.
    pub fn refresh(&mut self, roots: Option<&[String]>) -> ScanReport {
        self.resolver.refresh();
        self.run(Mode::Refresh, roots)
    }

    fn env(&self) -> Env {
        let plugins_dir = self.cfg.home.join(".claude/plugins");
        Env {
            home: self.cfg.home.clone(),
            managed: self.cfg.managed.clone(),
            plugins: std::fs::canonicalize(&plugins_dir).unwrap_or(plugins_dir),
        }
    }

    fn current_sig(&self, k: &str, tools: &HashMap<String, Resolution>) -> String {
        match k.strip_prefix("@tool:") {
            Some(t) => tools.get(t).map(Resolution::fingerprint).unwrap_or_default(),
            None => stat_sig(Path::new(k)),
        }
    }

    fn unchanged(&self, r: &SourceResult, tools: &HashMap<String, Resolution>) -> bool {
        !r.fingerprint.is_empty() && r.fingerprint.iter().all(|(k, v)| self.current_sig(k, tools) == *v)
    }

    fn source_path(&self, id: &str, root: &str) -> String {
        let h = &self.cfg.home;
        let r = Path::new(root);
        let p: PathBuf = match id {
            "claude:config" => h.join(".claude.json"),
            "claude:settings:user" => h.join(".claude/settings.json"),
            "claude:settings:project" => r.join(".claude/settings.json"),
            "claude:settings:local" => r.join(".claude/settings.local.json"),
            "claude:settings:managed" => self.cfg.managed.join("managed-settings.json"),
            "claude:mcp:managed" => self.cfg.managed.join("managed-mcp.json"),
            "claude:mcp:project" => r.join(".mcp.json"),
            "claude:files:user" => h.join(".claude"),
            "claude:files:project" => r.join(".claude"),
            "claude:files:managed" => self.cfg.managed.join(".claude/skills"),
            "claude:plugins" => h.join(".claude/plugins"),
            "claude:plugins:synced" => h.join(".claude/plugins/synced"),
            "claude:skills:synced" => h.join(".claude/skills/synced"),
            "codex:config.toml" if root.is_empty() => h.join(".codex/config.toml"),
            "codex:config.toml" => r.join(".codex/config.toml"),
            "codex:files:user" => h.join(".codex"),
            "codex:files:project" => r.join(".codex"),
            "opencode:config:user" | "opencode:files:user" => h.join(".config/opencode"),
            "opencode:config:project" | "opencode:files:project" => r.join(".opencode"),
            _ => PathBuf::new(),
        };
        p.to_string_lossy().into_owned()
    }

    fn run_plain(&self, env: &Env, id: &str, root: Option<&Root>) -> Out {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.cfg.panic_source.as_deref() == Some(id) {
            panic!("injected source panic");
        }
        let r = || root.expect("root-scoped source");
        match id {
            "claude:config" => claude::scan_config(env),
            "claude:settings:user" => claude::scan_settings_user(env),
            "claude:settings:project" => claude::scan_settings_root(env, r(), "project"),
            "claude:settings:local" => claude::scan_settings_root(env, r(), "local"),
            "claude:settings:managed" => claude::scan_settings_managed(env),
            "claude:mcp:managed" => claude::scan_mcp_managed(env),
            "claude:mcp:project" => claude::scan_mcp_project(r()),
            "claude:files:user" => claude::scan_files_user(env),
            "claude:files:project" => claude::scan_files_project(env, r()),
            "claude:files:managed" => claude::scan_files_managed(env),
            "claude:plugins" => plugins::scan_installed(env),
            "claude:plugins:synced" => plugins::scan_synced_plugins(env),
            "claude:skills:synced" => plugins::scan_synced_skills(env),
            "codex:config.toml" => match root {
                None => codex_src::scan_config_headers(&env.home.join(".codex/config.toml"), "user", ""),
                Some(r) => codex_src::scan_config_headers(&r.canon.join(".codex/config.toml"), "project", &r.raw),
            },
            "codex:files:user" => codex_src::scan_files_user(env),
            "codex:files:project" => codex_src::scan_files_project(env, r()),
            "opencode:config:user" => opencode_src::scan_config_user(env),
            "opencode:config:project" => opencode_src::scan_config_project(r()),
            "opencode:files:user" => opencode_src::scan_files_user(env),
            "opencode:files:project" => opencode_src::scan_files_project(r()),
            _ => Out::new(),
        }
    }

    fn to_result(&self, id: &str, root: &str, tool: &str, out: Out, extra: Vec<String>, tools: &HashMap<String, Resolution>) -> SourceResult {
        let mut fp = BTreeMap::new();
        for p in &out.touched {
            let k = p.to_string_lossy().into_owned();
            fp.insert(k.clone(), stat_sig(p));
        }
        for k in extra {
            let sig = self.current_sig(&k, tools);
            fp.insert(k, sig);
        }
        SourceResult {
            id: id.into(),
            tool: tool.into(),
            path: self.source_path(id, root),
            root: root.into(),
            status: out.status,
            code: out.code,
            scanned_at: now_secs(),
            fingerprint: fp,
            rows: out.rows,
            facts: out.facts,
            warnings: out.warnings,
            last_good: None,
        }
    }

    fn run(&mut self, mode: Mode, roots_in: Option<&[String]>) -> ScanReport {
        let started = Instant::now();
        let env = self.env();
        let mut report = ScanReport::default();
        let roots_known = roots_in.is_some();
        let mut roots_truncated = false;
        if let Some(list) = roots_in {
            let mut sorted: Vec<String> = list.to_vec();
            sorted.sort();
            sorted.dedup();
            if sorted.len() > self.cfg.limits.max_roots {
                sorted.truncate(self.cfg.limits.max_roots);
                roots_truncated = true;
            }
            self.roots = sorted;
        }
        let roots: Vec<Root> = self.roots.iter().map(|r| mk_root(r)).collect();

        let mut resolutions: HashMap<String, Resolution> = HashMap::new();
        for t in TOOLS {
            resolutions.insert(t.to_string(), self.resolver.resolve(t));
        }

        // Which sources exist now.
        let mut wanted: Vec<(&'static str, String, Option<usize>)> = Vec::new();
        for id in GLOBAL_PLAIN {
            wanted.push((id, String::new(), None));
        }
        wanted.push(("codex:config.toml", String::new(), None));
        let mut codex_roots = 0;
        let mut cli: Vec<(&'static str, String, Option<usize>)> = vec![("codex:mcp:global", String::new(), None), ("codex:plugins", String::new(), None)];
        for (i, r) in roots.iter().enumerate() {
            for id in ROOT_PLAIN {
                wanted.push((id, r.raw.clone(), Some(i)));
            }
            if r.canon.join(".codex").is_dir() && codex_roots < self.cfg.limits.max_codex_roots {
                codex_roots += 1;
                cli.push(("codex:mcp:root", r.raw.clone(), Some(i)));
            }
        }
        if roots_known {
            let keep: std::collections::HashSet<String> = wanted.iter().chain(cli.iter()).map(|(id, r, _)| key(id, r)).collect();
            self.sources.retain(|k, s| s.root.is_empty() || keep.contains(k));
        }

        let mut scanned: Vec<String> = Vec::new();
        for (id, root, ri) in &wanted {
            if !roots_known && !root.is_empty() {
                continue;
            }
            let k = key(id, root);
            let stale = match self.sources.get(&k) {
                None => true,
                Some(r) => mode == Mode::Refresh || retryable(r) || !self.unchanged(r, &resolutions),
            };
            if !stale {
                continue;
            }
            let tool = id.split(':').next().unwrap_or("");
            if started.elapsed() > self.cfg.limits.scan_budget {
                let mut r = self.sources.get(&k).cloned().unwrap_or_else(|| SourceResult { id: (*id).into(), root: root.clone(), tool: tool.into(), path: self.source_path(id, root), ..SourceResult::default() });
                r.status = "skipped".into();
                r.code = "budget-exhausted".into();
                r.fingerprint.clear();
                self.sources.insert(k, r);
                continue;
            }
            let rt = ri.map(|i| roots[i].clone());
            let out = std::panic::catch_unwind(AssertUnwindSafe(|| self.run_plain(&env, id, rt.as_ref())));
            let res = match out {
                Ok(out) => self.to_result(id, root, tool, out, Vec::new(), &resolutions),
                Err(_) => SourceResult { id: (*id).into(), root: root.clone(), tool: tool.into(), path: self.source_path(id, root), status: "error".into(), code: "scanner-panic".into(), scanned_at: now_secs(), ..SourceResult::default() },
            };
            self.sources.insert(k, res);
            scanned.push(k_pair(id, root));
        }

        // CLI sources.
        let mut jobs: Vec<Job> = Vec::new();
        let mut pending: Vec<(&'static str, String, Option<usize>)> = Vec::new();
        let codex_res = resolutions.get("codex").cloned().unwrap_or(Resolution { outcome: Outcome::Absent, version: String::new() });
        for (id, root, ri) in &cli {
            if !roots_known && !root.is_empty() {
                continue;
            }
            let k = key(id, root);
            let stale = match self.sources.get(&k) {
                None => true,
                Some(r) => mode == Mode::Refresh || retryable(r) || !self.unchanged(r, &resolutions),
            };
            if !stale {
                continue;
            }
            pending.push((*id, root.clone(), *ri));
            if let Outcome::Found(bin) = &codex_res.outcome {
                let (args, cwd): (Vec<&'static str>, PathBuf) = match *id {
                    "codex:plugins" => (vec!["plugin", "list", "--json"], self.cfg.home.clone()),
                    "codex:mcp:root" => (vec!["mcp", "list", "--json"], roots[ri.unwrap()].canon.clone()),
                    _ => (vec!["mcp", "list", "--json"], self.cfg.home.clone()),
                };
                jobs.push(Job { id, root: root.clone(), bin: bin.clone(), args, cwd });
            }
        }
        let ends = self.run_jobs(&jobs, &mut report);
        let mut ends: HashMap<String, JobEnd> = jobs.iter().zip(ends).map(|(j, e)| (key(j.id, &j.root), e)).collect();
        for (id, root, ri) in pending {
            let k = key(id, &root);
            let end = ends.remove(&k);
            let rt = ri.map(|i| roots[i].clone());
            let prev = self.sources.get(&k).and_then(|p| p.last_good.clone());
            let res = self.build_cli(id, &root, rt.as_ref(), end, &codex_res, prev, &resolutions);
            self.sources.insert(k, res);
            scanned.push(k_pair(id, &root));
        }

        // Tools.
        for t in TOOLS {
            let res = &resolutions[t];
            let fp = res.fingerprint();
            if mode == Mode::Refresh || self.tools.get(t).map(|e| e.fingerprint != fp).unwrap_or(true) {
                let (installed, path) = match &res.outcome {
                    Outcome::Found(p) => (true, p.to_string_lossy().into_owned()),
                    _ => (false, String::new()),
                };
                let lookup = match &res.outcome {
                    Outcome::Found(_) => "found",
                    Outcome::Absent => "absent",
                    Outcome::TimedOut => "timed-out",
                };
                self.tools.insert(t.into(), ToolEntry { tool: t.into(), fingerprint: fp, installed, version: res.version.clone(), lookup: lookup.into(), path, scanned_at: now_secs() });
                scanned.push(k_pair("tools", ""));
            }
        }

        report.rescanned = scanned.iter().map(|s| { let (a, b) = s.split_once('|').unwrap(); (a.to_string(), b.to_string()) }).collect();
        self.finish(mode, roots_truncated, &mut report);
        report
    }

    fn run_jobs(&self, jobs: &[Job], report: &mut ScanReport) -> Vec<JobEnd> {
        let n = jobs.len();
        let slots: Mutex<Vec<Option<JobEnd>>> = Mutex::new((0..n).map(|_| None).collect());
        let next = AtomicUsize::new(0);
        let calls = AtomicUsize::new(0);
        let start = Instant::now();
        let budget = self.cfg.limits.cli_budget;
        std::thread::scope(|s| {
            for _ in 0..self.cfg.limits.cli_concurrency.max(1).min(n) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= n {
                        break;
                    }
                    let end = if start.elapsed() >= budget {
                        JobEnd::Skipped
                    } else {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let j = &jobs[i];
                        JobEnd::Done(self.runner.run(&j.bin, &j.args, &j.cwd))
                    };
                    slots.lock().unwrap()[i] = Some(end);
                });
            }
        });
        report.cli_calls += calls.load(Ordering::SeqCst);
        slots.into_inner().unwrap().into_iter().map(|e| e.unwrap_or(JobEnd::Skipped)).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn build_cli(&self, id: &'static str, root: &str, rt: Option<&Root>, end: Option<JobEnd>, res: &Resolution, prev: Option<Vec<Raw>>, tools: &HashMap<String, Resolution>) -> SourceResult {
        let home_cfg = self.cfg.home.join(".codex/config.toml");
        let root_cfg = rt.map(|r| r.canon.join(".codex/config.toml"));
        let mut ctx = Ctx::new(id);
        let user_h: Headers = codex_src::headers_of(&home_cfg, &mut ctx);
        let root_h: Option<Headers> = root_cfg.as_ref().map(|p| codex_src::headers_of(p, &mut ctx));
        let mut extra = vec!["@tool:codex".to_string()];
        ctx.touch(&home_cfg);
        if let Some(r) = rt {
            ctx.touch(&r.canon.join(".codex"));
            if let Some(p) = &root_cfg {
                ctx.touch(p);
            }
        }
        extra.sort();
        // (status, code) of a call that could not be completed.
        let failure: Option<(&str, &str)> = match end {
            None => Some(match res.outcome {
                Outcome::Found(_) => ("skipped", "budget-exhausted"),
                _ => ("missing", "cli-missing"),
            }),
            Some(JobEnd::Skipped) => Some(("skipped", "budget-exhausted")),
            Some(JobEnd::Done(CliResult::Failed)) => Some(("error", "cli-failed")),
            Some(JobEnd::Done(CliResult::TimedOut)) => Some(("timeout", "timeout")),
            Some(JobEnd::Done(CliResult::Ok(_))) => None,
        };
        let mut decoded: Option<Vec<Raw>> = None;
        let mut failure = failure;
        let mut end = end;
        if failure.is_none() {
            if let Some(JobEnd::Done(CliResult::Ok(bytes))) = end.take() {
                decoded = if id == "codex:plugins" {
                    codex_src::decode_plugins(&bytes)
                } else {
                    codex_src::decode_mcp(&bytes, &user_h, root_h.as_ref(), root, id)
                };
                if decoded.is_none() {
                    failure = Some(("error", "wrong-type"));
                }
            }
        }
        let mut out = Out::new();
        let mut last_good = prev.clone();
        match (failure, decoded) {
            (None, Some(rows)) => {
                last_good = Some(rows.clone());
                out.rows = rows;
            }
            (Some((status, code)), _) => match &prev {
                Some(rows) => {
                    out.rows = rows.iter().cloned().map(|mut r| { r.stale = true; r }).collect();
                    out.status = "stale".into();
                    out.code = code.into();
                }
                None => {
                    if id != "codex:plugins" {
                        let (names, origin) = match &root_h {
                            Some(h) => (&h.mcp, "project"),
                            None => (&user_h.mcp, "user"),
                        };
                        for n in names {
                            let mut r = claude::raw("codex", "mcp", origin, n, id, Path::new(""));
                            r.root = root.into();
                            r.base = "unknown".into();
                            out.rows.push(r);
                        }
                    }
                    out.status = status.into();
                    out.code = code.into();
                }
            },
            _ => {}
        }
        let mut sr = self.to_result(id, root, "codex", out.finish(ctx), extra, tools);
        if sr.status.is_empty() {
            sr.status = "ok".into();
        }
        sr.last_good = last_good;
        sr
    }

    fn finish(&mut self, mode: Mode, roots_truncated: bool, report: &mut ScanReport) {
        let first = self.snapshot.is_none();
        let roots_changed = self.snapshot.as_ref().is_some_and(|s| s.roots != self.roots);
        if report.rescanned.is_empty() && !first && mode != Mode::Refresh && !roots_truncated && !roots_changed {
            report.generation = self.generation;
            return;
        }
        let list: Vec<&SourceResult> = self.sources.values().collect();
        let resolved = resolve::resolve(&self.roots, &list);
        let mut warnings: Vec<Warning> = list.iter().flat_map(|s| s.warnings.iter().cloned()).collect();
        warnings.extend(resolved.warnings);
        if roots_truncated {
            warnings.push(Warning { code: "roots-truncated".into(), ..Warning::default() });
        }
        let mut items: Vec<Item> = resolved.items;
        if items.len() > self.cfg.limits.max_items {
            items.truncate(self.cfg.limits.max_items);
            warnings.push(Warning { code: "items-truncated".into(), ..Warning::default() });
        }
        warnings.sort_by(|a, b| (&a.source, &a.code, &a.path).cmp(&(&b.source, &b.code, &b.path)));
        let mut sources: Vec<SourceStatus> = list
            .iter()
            .map(|s| SourceStatus { id: s.id.clone(), tool: s.tool.clone(), path: s.path.clone(), root: s.root.clone(), status: if s.status.is_empty() { "ok".into() } else { s.status.clone() }, code: s.code.clone(), scanned_at: s.scanned_at })
            .collect();
        sources.push(SourceStatus {
            id: "claude:mcp".into(),
            tool: "claude".into(),
            status: if resolved.policy { "partial" } else { "ok" }.into(),
            code: if resolved.policy { "mcp-policy-not-evaluated" } else { "" }.into(),
            scanned_at: now_secs(),
            ..SourceStatus::default()
        });
        sources.push(SourceStatus { id: "tools".into(), status: "ok".into(), scanned_at: now_secs(), ..SourceStatus::default() });
        sources.sort_by(|a, b| (&a.id, &a.root).cmp(&(&b.id, &b.root)));
        let tools: Vec<ToolStatus> = TOOLS
            .iter()
            .filter_map(|t| self.tools.get(*t))
            .map(|e| ToolStatus { tool: e.tool.clone(), installed: e.installed, version: e.version.clone(), lookup: e.lookup.clone(), path: e.path.clone() })
            .collect();
        let mut snap = Snapshot { version: VERSION, enabled: true, state: "ready".into(), refreshing: false, generation: self.generation, scanned_at: now_secs(), roots: self.roots.clone(), tools, sources, items, warnings };
        let differs = self.snapshot.as_ref().map(|old| !old.content_eq(&snap)).unwrap_or(true);
        if first || mode == Mode::Refresh || differs {
            self.generation += 1;
            report.changed = true;
        }
        snap.generation = self.generation;
        report.generation = self.generation;
        self.snapshot = Some(snap);
    }
}

fn k_pair(id: &str, root: &str) -> String {
    format!("{id}|{root}")
}
