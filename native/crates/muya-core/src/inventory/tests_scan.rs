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
