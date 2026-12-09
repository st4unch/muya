use super::scanner::Scanner;
use super::testkit::*;
use super::tools::CliResult;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

fn bump(p: &std::path::Path, secs: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(secs)).unwrap();
}

fn ids(r: &super::scanner::ScanReport) -> Vec<(String, String)> {
    r.rescanned.clone()
}

#[test]
fn inventory_fingerprint() {
    let fx = Fx::new();
    let codex = fx.shim("codex", 0);
    let r1 = fx.root("r1");
    let r2 = fx.root("r2");
    fx.w("r1/.codex/config.toml", "[mcp_servers.a]\n");
    fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}}}).to_string());
    fx.h(".codex/config.toml", "[mcp_servers.g]\n");
    let runner = Canned::new(|_, args, _| {
        if args[0] == "plugin" { CliResult::Ok(b"{\"installed\":[]}".to_vec()) } else { CliResult::Ok(b"[]".to_vec()) }
    });
    let mut sc = Scanner::new(fx.config(), Arc::new(runner.clone()));
    let first = sc.revalidate(Some(&[r1.clone()]));
    assert!(first.changed && first.generation == 1);
    // Unchanged files: no source is scanned and no runner call is made.
    let before = runner.count();
    let r = sc.revalidate(Some(&[r1.clone()]));
    assert!(r.rescanned.is_empty(), "{:?}", r.rescanned);
    assert_eq!((runner.count(), r.changed, r.generation), (before, false, 1));
    // Rewriting .claude.json rescans only Claude sources.
    fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}, "v": {"command": "y"}}}).to_string());
    let r = sc.revalidate(Some(&[r1.clone()]));
    assert_eq!(ids(&r), [("claude:config".to_string(), String::new())]);
    assert_eq!(runner.count(), before);
    // Changing <root>/.codex/config.toml invokes the runner for that root only.
    fx.w("r1/.codex/config.toml", "[mcp_servers.a]\n[mcp_servers.b]\n");
    let r = sc.revalidate(Some(&[r1.clone()]));
    assert_eq!(runner.count(), before + 1);
    assert!(runner.log.lock().unwrap().last().unwrap().1 == r1);
    assert!(r.rescanned.iter().all(|x| x.1 == r1));
    // Adding a root scans only that root's sources.
    let r = sc.revalidate(Some(&[r1.clone(), r2.clone()]));
    assert!(!r.rescanned.is_empty() && r.rescanned.iter().all(|x| x.1 == r2), "{:?}", r.rescanned);
    // New files flip exactly the owning source.
    let roots = [r1.clone(), r2.clone()];
    fx.h(".claude/skills/x/SKILL.md", "x");
    assert_eq!(ids(&sc.revalidate(Some(&roots))), [("claude:files:user".to_string(), String::new())]);
    fx.w("r2/.mcp.json", &json!({"mcpServers": {}}).to_string());
    assert_eq!(ids(&sc.revalidate(Some(&roots))), [("claude:mcp:project".to_string(), r2.clone())]);
    let n = runner.count();
    std::fs::create_dir_all(fx.base.join("r2/.codex")).unwrap();
    assert_eq!(ids(&sc.revalidate(Some(&roots))), [("codex:mcp:root".to_string(), r2.clone())]);
    assert_eq!(runner.count(), n + 1);
    // A replaced codex binary and a rewritten ~/.codex/config.toml flip the Codex call, not Claude.
    std::fs::write(&codex, "#!/bin/sh\necho codex-cli 9.9.9\n").unwrap();
    bump(&codex, 5);
    let r = sc.revalidate(Some(&roots));
    assert!(r.rescanned.iter().any(|x| x.0 == "codex:mcp:global"));
    assert!(!r.rescanned.iter().any(|x| x.0.starts_with("claude:")), "{:?}", r.rescanned);
    fx.h(".codex/config.toml", "[mcp_servers.g]\n[mcp_servers.h]\n");
    let r = sc.revalidate(Some(&roots));
    assert!(r.rescanned.iter().any(|x| x.0 == "codex:mcp:global"));
    assert!(!r.rescanned.iter().any(|x| x.0.starts_with("claude:")));
    // Roots not known yet: nothing root-scoped is rescanned or dropped.
    fx.w("r1/.mcp.json", &json!({"mcpServers": {"late": {"command": "x"}}}).to_string());
    let r = sc.revalidate(None);
    assert!(r.rescanned.iter().all(|x| x.1.is_empty()));
    assert_eq!(sc.snapshot().unwrap().roots.len(), 2);
    // Removing a root drops its sources.
    sc.revalidate(Some(&[r1.clone()]));
    assert!(sc.source("claude:mcp:project", &r2).is_none());
    assert!(sc.snapshot().unwrap().items.iter().all(|i| i.root != r2));
}

#[test]
fn inventory_generation_rule() {
    let fx = Fx::new();
    fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}}}).to_string());
    let (mut sc, _) = fx.scanner();
    assert_eq!(sc.revalidate(Some(&[])).generation, 1);
    let r = sc.revalidate(Some(&[]));
    assert_eq!((r.generation, r.changed), (1, false));
    let r = sc.refresh(Some(&[]));
    assert_eq!((r.generation, r.changed), (2, true));
    // Identical content with a new mtime: rescanned, no change.
    let p = fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}}}).to_string());
    bump(&p, 3);
    let r = sc.revalidate(Some(&[]));
    assert_eq!((r.rescanned.len(), r.generation, r.changed), (1, 2, false));
    fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}, "w": {"command": "y"}}}).to_string());
    let r = sc.revalidate(Some(&[]));
    assert_eq!((r.generation, r.changed), (3, true));
    let cache = sc.to_cache();
    let sc2 = Scanner::from_cache(fx.config(), Arc::new(Canned::new(|_, _, _| CliResult::Failed)), &cache).unwrap();
    assert_eq!(sc2.generation(), 3);
    assert!(Scanner::from_cache(fx.config(), Arc::new(Canned::new(|_, _, _| CliResult::Failed)), "{\"version\":99}").is_err());
    assert!(Scanner::from_cache(fx.config(), Arc::new(Canned::new(|_, _, _| CliResult::Failed)), "not json").is_err());
    // The per-source part of the cache holds raw rows without any resolved state.
    let v: serde_json::Value = serde_json::from_str(&cache).unwrap();
    for src in v["sources"].as_array().unwrap() {
        let text = src.to_string();
        assert!(!text.contains("\"state\"") && !text.contains("rootStates"), "{text}");
    }
}

#[test]
fn inventory_scan_isolation() {
    // One panicking source leaves the others served and is retried by the next revalidation.
    let fx = Fx::new();
    fx.h(".claude.json", &json!({"mcpServers": {"u": {"command": "x"}}}).to_string());
    fx.h(".claude/agents/a.md", "x");
    let mut cfg = fx.config();
    cfg.panic_source = Some("claude:config".into());
    let mut sc = Scanner::new(cfg, Arc::new(Canned::new(|_, _, _| CliResult::Failed)));
    sc.refresh(Some(&[]));
    let snap = sc.snapshot().unwrap();
    let st = snap.sources.iter().find(|x| x.id == "claude:config").unwrap();
    assert_eq!((st.status.as_str(), st.code.as_str()), ("error", "scanner-panic"));
    assert!(snap.items.iter().any(|i| i.name == "a") && !snap.items.iter().any(|i| i.name == "u"));
    let r = sc.revalidate(Some(&[]));
    assert!(r.rescanned.iter().any(|x| x.0 == "claude:config"), "scanner-panic is retried");
    // A dropped root is gone from the snapshot even when nothing else was rescanned.
    let fx = Fx::new();
    let r1 = fx.root("r1");
    fx.w("r1/.mcp.json", &json!({"mcpServers": {"p": {"command": "x"}}}).to_string());
    let (mut sc, _) = fx.scanner();
    sc.refresh(Some(&[r1.clone()]));
    assert!(sc.snapshot().unwrap().items.iter().any(|i| i.name == "p"));
    let r = sc.revalidate(Some(&[]));
    assert!(r.rescanned.iter().all(|x| x.0 == "tools") && r.changed);
    assert!(!sc.snapshot().unwrap().items.iter().any(|i| i.name == "p"));
}

#[test]
fn inventory_cli_limits_core() {
    // At most 2 calls at once; calls not started within the budget are skipped.
    let fx = Fx::new();
    fx.shim("codex", 0);
    let mut roots = Vec::new();
    for i in 0..12 {
        fx.w(&format!("r{i:02}/.codex/config.toml"), "");
        roots.push(fx.base.join(format!("r{i:02}")).to_string_lossy().into_owned());
    }
    let live = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (l, p) = (live.clone(), peak.clone());
    let runner = Canned::new(move |_, _, _| {
        let now = l.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        p.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(150));
        l.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        CliResult::Ok(b"[]".to_vec())
    });
    let mut cfg = fx.config();
    cfg.limits.cli_budget = Duration::from_millis(450);
    let mut sc = Scanner::new(cfg, Arc::new(runner.clone()));
    sc.refresh(Some(&roots));
    assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 2);
    let snap = sc.snapshot().unwrap();
    let skipped = snap.sources.iter().filter(|x| x.status == "skipped" && x.code == "budget-exhausted").count();
    assert!(skipped >= 1 && skipped < 14, "{skipped}");
    assert_eq!(runner.count() + skipped, 14, "every call either ran or was skipped");
    let d = super::scanner::Limits::default();
    assert_eq!((d.cli_timeout, d.cli_concurrency, d.cli_budget), (Duration::from_secs(4), 2, Duration::from_secs(20)));
    // The cap on roots and items.
    let fx = Fx::new();
    let many: Vec<String> = (0..70).map(|i| fx.root(&format!("m{i:02}"))).collect();
    fx.h(".claude/agents/a.md", "x");
    fx.h(".claude/agents/b.md", "x");
    let mut cfg = fx.config();
    cfg.limits.max_items = 1;
    let mut sc = Scanner::new(cfg, Arc::new(Canned::new(|_, _, _| CliResult::Failed)));
    sc.refresh(Some(&many));
    let snap = sc.snapshot().unwrap();
    assert_eq!(snap.roots.len(), 64);
    let codes = warn_codes(snap);
    assert!(codes.contains(&"roots-truncated".to_string()) && codes.contains(&"items-truncated".to_string()));
    assert_eq!(snap.items.len(), 1);
}
