//! resources-inventory AC16: the scan's CLI limits against real children that never exit. Alone in
//! its binary so the hanging children cannot slow another test's timing assertions.

mod common;
#[path = "common/inv_fx.rs"]
mod inv_fx;

use common::App;
use inv_fx::*;
use muya_core::inventory::scanner::Limits;
use muya_core::inventory::tools::{CliRunner, ProcessRunner};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn pids(file: &std::path::Path, tag: &str) -> Vec<i32> {
    std::fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| l.strip_prefix(tag)?.trim().parse().ok()).collect()
}

#[test]
fn inventory_cli_limits() {
    common::fake_home();
    // The defaults are the numbers of the PRD.
    let d = Limits::default();
    assert_eq!((d.cli_timeout, d.cli_concurrency, d.cli_budget), (Duration::from_secs(4), 2, Duration::from_secs(20)));

    let fx = Fx::new("limits");
    let log = fx.base.join("pids.log");
    shim(
        &fx.tools.join("codex"),
        &format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"codex-cli 0.144.4\"; exit 0; fi\necho \"S $$\" >> '{0}'\nsleep 600 &\necho \"G $!\" >> '{0}'\nwait\n", log.display()),
    );
    let roots: Vec<String> = (0..12)
        .map(|i| {
            let r = fx.root(&format!("root{i:02}"));
            std::fs::create_dir_all(format!("{r}/.codex")).unwrap();
            r
        })
        .collect();
    let runner: Arc<dyn CliRunner> = Arc::new(ProcessRunner { timeout: Duration::from_millis(200) });
    let rg = {
        let roots = roots.clone();
        let m = muyad::Muyad::offline(&fx.base.join("no-ptyd.sock"), "0.1.0+5.0.99");
        let mut cfg = fx.host_cfg(runner, Arc::new(|_| {}));
        cfg.scanner.limits = Limits { cli_timeout: Duration::from_millis(200), cli_budget: Duration::from_secs(1), cli_concurrency: 2, ..Limits::default() };
        cfg.roots = Arc::new(move || roots.clone());
        let host = muyad::inventory_host::InventoryHost::start(cfg);
        m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client_at(&fx.home.join(".claude"))).with_muyad(Arc::downgrade(&m)).with_inventory(host.clone()));
        Rig { m, host }
    };
    rg.host.roots_pushed();

    // Sample the children while the scan runs.
    let done = Arc::new(AtomicBool::new(false));
    // pid -> (first seen, died at)
    let seen: Arc<Mutex<HashMap<i32, (Instant, Option<Instant>)>>> = Arc::default();
    let max_shims = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sampler = {
        let (done, seen, max_shims, log) = (done.clone(), seen.clone(), max_shims.clone(), log.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let now = Instant::now();
                let (shims, grands) = (pids(&log, "S"), pids(&log, "G"));
                let mut s = seen.lock().unwrap();
                for p in shims.iter().chain(grands.iter()) {
                    let e = s.entry(*p).or_insert((now, None));
                    if e.1.is_none() && !alive(*p) {
                        e.1 = Some(now);
                    }
                }
                max_shims.fetch_max(shims.iter().filter(|p| alive(**p)).count(), Ordering::SeqCst);
                drop(s);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };

    let mut app = App::connect(&rg.m, muya_proto::PROTO_MINOR);
    let _ = app.rpc("resources.inventory", "{}").unwrap();
    assert!(rg.host.wait_idle(Duration::from_secs(60)));
    std::thread::sleep(Duration::from_millis(400));
    done.store(true, Ordering::SeqCst);
    sampler.join().unwrap();

    let reply: Value = app.rpc("resources.inventory", "{}").unwrap();
    assert_eq!(reply["state"], "ready");
    let cli: Vec<&Value> = reply["sources"].as_array().unwrap().iter().filter(|s| matches!(s["id"].as_str(), Some("codex:mcp:global" | "codex:mcp:root" | "codex:plugins"))).collect();
    assert_eq!(cli.len(), 14, "global + plugins + 12 roots");
    let timed: Vec<_> = cli.iter().filter(|s| s["status"] == "timeout" && s["code"] == "timeout").collect();
    let skipped: Vec<_> = cli.iter().filter(|s| s["status"] == "skipped" && s["code"] == "budget-exhausted").collect();
    assert!(!timed.is_empty() && !skipped.is_empty(), "timed out {} skipped {}", timed.len(), skipped.len());
    assert_eq!(timed.len() + skipped.len(), 14, "every call is either started and timed out, or skipped: {cli:?}");
    let shims = pids(&log, "S");
    assert_eq!(shims.len(), timed.len(), "the started calls are the timed-out ones");
    assert!(max_shims.load(Ordering::SeqCst) <= 2, "children alive at once: {}", max_shims.load(Ordering::SeqCst));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), shims.len() * 2, "every shim and its grandchild was seen");
    for (pid, (first, died)) in seen.iter() {
        let died = died.unwrap_or_else(|| panic!("pid {pid} is still alive"));
        assert!(died.duration_since(*first) <= Duration::from_secs(1), "pid {pid} lived {:?}", died.duration_since(*first));
        assert!(!alive(*pid));
    }
}
