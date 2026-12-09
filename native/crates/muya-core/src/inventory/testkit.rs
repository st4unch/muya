//! Fixture HOMEs, shims and injected runners for the `inventory_*` tests. Nothing here starts
//! the host's shell or finds a host-installed tool.

use super::model::{Item, Snapshot};
use super::scanner::{Config, Scanner};
use super::tools::{CliResult, CliRunner, ResolverConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub type Handler = dyn Fn(&Path, &[&str], &Path) -> CliResult + Send + Sync;

pub struct Canned {
    pub calls: AtomicUsize,
    pub log: Mutex<Vec<(String, String)>>,
    pub handler: Mutex<Box<Handler>>,
}

impl Canned {
    pub fn new(h: impl Fn(&Path, &[&str], &Path) -> CliResult + Send + Sync + 'static) -> Arc<Canned> {
        Arc::new(Canned { calls: AtomicUsize::new(0), log: Mutex::new(Vec::new()), handler: Mutex::new(Box::new(h)) })
    }
    pub fn set(&self, h: impl Fn(&Path, &[&str], &Path) -> CliResult + Send + Sync + 'static) {
        *self.handler.lock().unwrap() = Box::new(h);
    }
    pub fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl CliRunner for Arc<Canned> {
    fn run(&self, bin: &Path, args: &[&str], cwd: &Path) -> CliResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.log.lock().unwrap().push((args.join(" "), cwd.to_string_lossy().into_owned()));
        (self.handler.lock().unwrap())(bin, args, cwd)
    }
}

pub struct Fx {
    /// Held to keep the temp dir alive.
    #[allow(dead_code)]
    pub dir: tempfile::TempDir,
    pub base: PathBuf,
    pub home: PathBuf,
    pub managed: PathBuf,
    pub bin: PathBuf,
}

impl Fx {
    pub fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let home = base.join("home");
        let bin = base.join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        Fx { managed: base.join("managed"), dir, base, home, bin }
    }

    pub fn w(&self, rel: &str, body: &str) -> PathBuf {
        let p = if rel.starts_with('/') { PathBuf::from(rel) } else { self.base.join(rel) };
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }
    pub fn h(&self, rel: &str, body: &str) -> PathBuf {
        self.w(&format!("home/{rel}"), body)
    }
    pub fn root(&self, rel: &str) -> String {
        let p = self.base.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// A shim that answers `--version` with exit `code`.
    pub fn shim(&self, tool: &str, code: i32) -> PathBuf {
        let p = self.w(&format!("bin/{tool}"), &format!("#!/bin/sh\necho \"{tool}-cli 1.2.3\"\nexit {code}\n"));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The first start of a new executable can be slow; do it before a time limit applies.
        let _ = std::process::Command::new(&p).stdin(std::process::Stdio::null()).output();
        p
    }

    pub fn config(&self) -> Config {
        let mut resolver = ResolverConfig::with_defaults(self.home.clone(), Vec::new(), None, vec![self.bin.clone()]);
        resolver.budget = std::time::Duration::from_secs(20);
        resolver.step_cut = std::time::Duration::from_secs(10);
        Config::new(self.home.clone(), self.managed.clone(), resolver)
    }

    pub fn scanner(&self) -> (Scanner, Arc<Canned>) {
        let runner = Canned::new(|_, _, _| CliResult::Failed);
        (Scanner::new(self.config(), Arc::new(runner.clone())), runner)
    }

    pub fn scan(&self, roots: &[String]) -> Snapshot {
        let (mut s, _) = self.scanner();
        s.refresh(Some(roots));
        s.snapshot().unwrap().clone()
    }
}

pub fn items<'a>(s: &'a Snapshot, tool: &str, kind: &str) -> Vec<&'a Item> {
    s.items.iter().filter(|i| i.tool == tool && i.kind == kind).collect()
}

pub fn find<'a>(s: &'a Snapshot, tool: &str, kind: &str, name: &str) -> &'a Item {
    s.items
        .iter()
        .find(|i| i.tool == tool && i.kind == kind && i.name == name)
        .unwrap_or_else(|| panic!("no {tool} {kind} {name}"))
}

pub fn warn_codes(s: &Snapshot) -> Vec<String> {
    s.warnings.iter().map(|w| w.code.clone()).collect()
}
