//! In-process fixtures of the resources-inventory daemon tests: a fixture HOME, shim tools found
//! only through injected candidate folders, a counting CLI runner and a muyad with the host
//! attached. Nothing here reads the process environment, starts the host's shell or finds a
//! host-installed tool.
#![allow(dead_code)]

use muya_core::inventory::scanner::Config;
use muya_core::inventory::tools::{CliResult, CliRunner, ResolverConfig};
use muyad::inventory_host::{Emit, HostConfig, InventoryHost, EVENT};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Fx {
    pub base: PathBuf,
    pub home: PathBuf,
    pub managed: PathBuf,
    pub path_bin: PathBuf,
    pub tools: PathBuf,
    pub state: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

pub fn shim(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The first start of a new executable is slow on macOS; do it before a time limit applies.
    let _ = std::process::Command::new(path).arg("--version").stdout(std::process::Stdio::null()).status();
}

impl Fx {
    pub fn new(tag: &str) -> Fx {
        let raw = PathBuf::from(format!("/tmp/mhd-inv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raw);
        let dirs = ["home", "managed", "bin", "tools", "state"];
        for d in dirs {
            std::fs::create_dir_all(raw.join(d)).unwrap();
        }
        let base = std::fs::canonicalize(&raw).unwrap();
        let fx = Fx { home: base.join("home"), managed: base.join("managed"), path_bin: base.join("bin"), tools: base.join("tools"), state: base.join("state"), base };
        shim(&fx.path_bin.join("claude"), "#!/bin/sh\necho \"2.1.0 (Claude Code)\"\n");
        shim(&fx.tools.join("codex"), "#!/bin/sh\necho \"codex-cli 0.144.4\"\n");
        fx
    }

    /// A file below HOME.
    pub fn h(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }

    /// A pushed-root folder below the fixture.
    pub fn root(&self, rel: &str) -> String {
        let p = self.base.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    pub fn scanner_cfg(&self) -> Config {
        let resolver = ResolverConfig::with_defaults(self.home.clone(), vec![self.path_bin.clone()], None, vec![self.tools.clone()]);
        Config::new(self.home.clone(), self.managed.clone(), resolver)
    }

    /// Floor 0 and a fixed empty roots list: tests that need more set it themselves.
    pub fn host_cfg(&self, runner: Arc<dyn CliRunner>, emit: Emit) -> HostConfig {
        let mut cfg = HostConfig::new(self.scanner_cfg(), runner, Some(self.state.clone()), emit);
        cfg.floor = Duration::ZERO;
        cfg.roots = Arc::new(Vec::new);
        cfg
    }

    pub fn cache(&self) -> PathBuf {
        self.state.join(muyad::inventory_host::CACHE_FILE)
    }
}

type Handler = dyn Fn(&[&str]) -> CliResult + Send + Sync;

/// Counts every call; the handler decides the answer.
pub struct Fake {
    pub calls: AtomicUsize,
    h: Mutex<Box<Handler>>,
}

impl Fake {
    pub fn new(h: impl Fn(&[&str]) -> CliResult + Send + Sync + 'static) -> Arc<Fake> {
        Arc::new(Fake { calls: AtomicUsize::new(0), h: Mutex::new(Box::new(h)) })
    }
    /// Answers like codex-cli 0.144.4 with one MCP server and one installed plugin.
    pub fn codex() -> Arc<Fake> {
        Fake::new(|args| CliResult::Ok(codex_answer(args)))
    }
    pub fn set(&self, h: impl Fn(&[&str]) -> CliResult + Send + Sync + 'static) {
        *self.h.lock().unwrap() = Box::new(h);
    }
    pub fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

pub fn codex_answer(args: &[&str]) -> Vec<u8> {
    if args[0] == "plugin" {
        br#"{"installed":[{"name":"cp","pluginId":"cp@m","enabled":true}],"available":[]}"#.to_vec()
    } else {
        br#"[{"name":"cx","enabled":true,"disabled_reason":null,"auth_status":"unsupported","transport":{"type":"stdio","command":"npx"}}]"#.to_vec()
    }
}

impl CliRunner for Fake {
    fn run(&self, _bin: &Path, args: &[&str], _cwd: &Path) -> CliResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        (self.h.lock().unwrap())(args)
    }
}

pub fn runner(f: &Arc<Fake>) -> Arc<dyn CliRunner> {
    f.clone()
}

pub struct Rig {
    pub m: Arc<muyad::Muyad>,
    pub host: Arc<InventoryHost>,
}

/// A muyad (no ptyd) with the inventory host attached; events go to attached clients.
pub fn rig(fx: &Fx, fake: &Arc<Fake>, tweak: impl FnOnce(&mut HostConfig)) -> Rig {
    let m = muyad::Muyad::offline(&fx.base.join("no-ptyd.sock"), "0.1.0+5.0.99");
    let weak = Arc::downgrade(&m);
    let emit: Emit = Arc::new(move |generation| {
        if let Some(m) = weak.upgrade() {
            let _ = m.emit_event(EVENT, &serde_json::json!({ "generation": generation }));
        }
    });
    let mut cfg = fx.host_cfg(runner(fake), emit);
    tweak(&mut cfg);
    let host = InventoryHost::start(cfg);
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client_at(&fx.home.join(".claude"))).with_muyad(Arc::downgrade(&m)).with_inventory(host.clone()));
    Rig { m, host }
}

pub fn inventory_events(app: &mut crate::common::App) -> Vec<serde_json::Value> {
    app.pump(Duration::from_millis(250));
    app.events.iter().filter(|(n, _)| n == EVENT).map(|(_, p)| serde_json::from_str(p).unwrap()).collect()
}
