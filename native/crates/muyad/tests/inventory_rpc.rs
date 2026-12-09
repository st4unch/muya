//! resources-inventory daemon criteria AC14, AC15, AC17, AC21, AC38, AC43: the two Rpc methods, the
//! scan thread, the cache and the generation rule, against an in-process muyad with an attached
//! app client.

mod common;
#[path = "common/inv_fx.rs"]
mod inv_fx;

use common::App;
use inv_fx::*;
use muya_core::inventory::tools::CliResult;
use muyad::inventory_host::Gate;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Barrier, Once};
use std::time::{Duration, Instant};

/// The legacy `resources.list` of AC21 runs in this process: its PATH, SHELL and tool candidates
/// are set before its resolver first looks, so no host tool or start-up file is ever reached.
fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        common::fake_home();
        let dir = std::path::PathBuf::from(format!("/tmp/mhd-inv-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = dir.join("shell");
        std::fs::write(&shell, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: first thing every test of this binary does, before the resolver reads the environment.
        unsafe {
            std::env::set_var("PATH", "/usr/bin:/bin");
            std::env::set_var("SHELL", &shell);
            std::env::set_var("MUYA_TEST_TOOL_CANDIDATES", "");
        }
    });
}

fn inv(app: &mut App) -> Value {
    app.rpc("resources.inventory", "{}").unwrap()
}

fn items<'a>(v: &'a Value) -> &'a Vec<Value> {
    v["items"].as_array().unwrap()
}

fn has_item(v: &Value, tool: &str, kind: &str, name: &str, root: &str) -> bool {
    items(v).iter().any(|i| i["tool"] == tool && i["kind"] == kind && i["name"] == name && i["root"] == root)
}

const IDS: [&str; 24] = [
    "claude:config", "claude:settings:user", "claude:settings:project", "claude:settings:local", "claude:settings:managed",
    "claude:mcp:managed", "claude:mcp:project", "claude:files:user", "claude:files:project", "claude:files:managed",
    "claude:plugins", "claude:plugins:synced", "claude:skills:synced", "codex:mcp:global", "codex:mcp:root", "codex:plugins",
    "codex:config.toml", "codex:files:user", "codex:files:project", "opencode:config:user", "opencode:config:project",
    "opencode:files:user", "opencode:files:project", "tools",
];

#[test]
fn inventory_rpc_cached() {
    init_env();
    let fx = Fx::new("cached");
    fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    let root = fx.root("proj");
    std::fs::create_dir_all(format!("{root}/.codex")).unwrap();
    let gate = Gate::closed();
    let fake = Fake::codex();
    let r = rig(&fx, &fake, |c| {
        c.gate = Some(gate.clone());
        // One scan only: the trailing revalidation of the calls below must not start a second one.
        c.floor = Duration::from_secs(600);
        let root = root.clone();
        c.roots = Arc::new(move || vec![root.clone()]);
    });
    r.host.roots_pushed();
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    // The first call asks for the first scan; it is then held at the gate.
    let first = inv(&mut app);
    assert!(first["state"] == "never" || first["state"] == "scanning", "{first}");
    let end = Instant::now() + Duration::from_secs(10);
    while gate.entered() == 0 {
        assert!(Instant::now() < end, "the scan never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let t = Instant::now();
    let during = inv(&mut app);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(50), "{took:?}");
    assert_eq!(during["state"], "scanning");
    assert_eq!(during["items"].as_array().unwrap().len(), 0);
    assert!(inventory_events(&mut app).is_empty(), "no event while the scan is held");
    gate.open();
    let end = Instant::now() + Duration::from_secs(15);
    let mut events = vec![];
    while events.is_empty() {
        assert!(Instant::now() < end, "no resources.inventory_changed event");
        events = inventory_events(&mut app);
    }
    assert_eq!(events, vec![json!({"generation": 1})], "exactly one event");
    let ready = inv(&mut app);
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["refreshing"], false);
    assert_eq!(ready["enabled"], true);
    assert_eq!(ready["generation"], 1);
    assert!(ready["scannedAt"].as_u64().unwrap() > 0);
    assert!(has_item(&ready, "claude", "mcp", "u1", ""), "{ready}");
    // One status per source of §2.1.1 (plus the synthetic claude:mcp); the one pushed root adds its own.
    let mut seen: Vec<String> = ready["sources"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect();
    seen.sort();
    let mut want: Vec<String> = IDS.iter().map(|s| s.to_string()).collect();
    want.push("claude:mcp".into());
    want.push("codex:config.toml".into());
    want.sort();
    assert_eq!(seen, want);
    let tools = ready["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    let tool = |n: &str| tools.iter().find(|t| t["tool"] == n).unwrap().clone();
    assert_eq!((tool("claude")["installed"].clone(), tool("claude")["version"].clone()), (json!(true), json!("2.1.0")));
    assert_eq!((tool("codex")["installed"].clone(), tool("codex")["version"].clone()), (json!(true), json!("0.144.4")));
    assert_eq!(tool("opencode")["installed"], false);
    assert!(tool("opencode")["version"].is_string());
}

#[test]
fn inventory_single_flight() {
    init_env();
    let fx = Fx::new("single");
    fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    let gate = Gate::closed();
    let fake = Fake::codex();
    let r = rig(&fx, &fake, |c| c.gate = Some(gate.clone()));
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    let _ = inv(&mut app);
    let end = Instant::now() + Duration::from_secs(10);
    while gate.entered() == 0 {
        assert!(Instant::now() < end, "the scan never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let barrier = Arc::new(Barrier::new(20));
    let mut apps: Vec<App> = (0..20).map(|_| App::connect(&r.m, muya_proto::PROTO_MINOR)).collect();
    let handles: Vec<_> = apps
        .drain(..)
        .map(|mut a| {
            let b = barrier.clone();
            std::thread::spawn(move || {
                b.wait();
                let t = Instant::now();
                let reply = a.rpc("resources.inventory_refresh", "{}").unwrap();
                (t.elapsed(), reply)
            })
        })
        .collect();
    for h in handles {
        let (took, reply) = h.join().unwrap();
        assert!(took < Duration::from_millis(50), "{took:?}");
        assert!(reply["generation"].is_u64() && reply["started"] == false, "{reply}");
    }
    gate.open();
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.host.stats().scans_started, 2, "the gated scan and one coalesced follow-up");
    assert_eq!(gate.entered(), 2);
}

fn tree_has_key(v: &Value, keys: &[&str]) -> bool {
    match v {
        Value::Object(m) => m.iter().any(|(k, x)| keys.contains(&k.as_str()) || tree_has_key(x, keys)),
        Value::Array(a) => a.iter().any(|x| tree_has_key(x, keys)),
        _ => false,
    }
}

fn tmp_leftovers(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".resources-inventory.json")).count()
}

#[test]
fn inventory_cache() {
    init_env();
    let fx = Fx::new("cache");
    fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    let fake = Fake::codex();
    // First muyad: a scan writes the cache.
    let first_gen;
    {
        let r = rig(&fx, &fake, |_| {});
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let _ = inv(&mut app);
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        first_gen = inv(&mut app)["generation"].as_u64().unwrap();
        assert!(r.host.wait_idle(Duration::from_secs(20)));
    }
    assert!(fake.count() > 0, "the codex runner ran in the first scan");
    let path = fx.cache();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let body = std::fs::read_to_string(&path).unwrap();
    let cache: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cache["version"], 1);
    let sources = cache["sources"].as_array().unwrap();
    assert!(sources.iter().any(|s| !s["rows"].as_array().unwrap().is_empty()), "raw rows are cached");
    assert!(!tree_has_key(&json!(sources), &["state", "rootStates"]), "the per-source part holds no resolved state");

    // A new muyad on the same state directory serves the cache before any scan.
    {
        let fake2 = Fake::codex();
        let gate = Gate::closed();
        let r = rig(&fx, &fake2, |c| c.gate = Some(gate.clone()));
        assert_eq!(r.host.served_generation(), first_gen);
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let reply = inv(&mut app);
        assert_eq!(reply["state"], "ready", "before any scan");
        assert!(has_item(&reply, "claude", "mcp", "u1", ""));
        gate.open();
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        let st = r.host.stats();
        assert_eq!(st.scans_started, 1);
        assert!(st.last_rescanned.is_empty(), "scanned sources: {:?}", st.last_rescanned);
        assert_eq!(fake2.count(), 0, "the first revalidation invokes the runner 0 times");
    }

    // A kill between the temp write and the rename leaves the previous file readable.
    {
        let fake3 = Fake::codex();
        let r = rig(&fx, &fake3, |c| c.crash_before_rename.store(true, std::sync::atomic::Ordering::SeqCst));
        fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"},"u2":{"command":"node"}}}"#);
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let _ = inv(&mut app);
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        assert_eq!(r.host.stats().last_rescanned, vec![("claude:config".to_string(), String::new())], "the change was scanned");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body, "the previous cache file is untouched");
        assert!(tmp_leftovers(&fx.state) >= 1, "the killed writer's temp file is left behind");
    }

    // Newer version: never, and the file is byte-identical after a full scan. Corrupt: never, not deleted.
    let newer = r#"{"version":99,"generation":7,"sources":[{"id":"x"}]}"#;
    std::fs::write(&path, newer).unwrap();
    {
        let r = rig(&fx, &fake, |_| {});
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let reply = inv(&mut app);
        assert_eq!(reply["state"], "never");
        assert_eq!(items(&reply).len(), 0);
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        assert_eq!(inv(&mut app)["state"], "ready", "the scan still serves this daemon");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer, "a newer file is never replaced");
    }
    std::fs::write(&path, "{ not json").unwrap();
    {
        let gate = Gate::closed();
        let r = rig(&fx, &fake, |c| c.gate = Some(gate.clone()));
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let reply = inv(&mut app);
        assert_eq!(reply["state"], "never");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json", "not deleted at start");
        gate.open();
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        assert!(path.exists());
    }
}

#[test]
fn inventory_panic_isolated() {
    init_env();
    let fx = Fx::new("panic");
    fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    fx.h(".claude/skills/s1/SKILL.md", "---\nname: s1\ndescription: one\n---\n");
    let fake = Fake::codex();
    let r = rig(&fx, &fake, |c| c.scanner.panic_source = Some("claude:config".into()));
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let reply = inv(&mut app);
    assert_eq!(reply["state"], "ready");
    let src = reply["sources"].as_array().unwrap().iter().find(|s| s["id"] == "claude:config").unwrap().clone();
    assert_eq!((src["status"].clone(), src["code"].clone()), (json!("error"), json!("scanner-panic")));
    assert!(has_item(&reply, "claude", "skill", "s1", ""), "another source's items survive: {reply}");
    assert!(!has_item(&reply, "claude", "mcp", "u1", ""), "the panicking source yields no rows");
    // The daemon still answers the legacy list.
    let list = app.rpc("resources.list", "{}").unwrap();
    assert!(list["skills"].is_array());
}

#[test]
fn inventory_roots_and_floor() {
    init_env();
    let fx = Fx::new("roots");
    let r1 = fx.root("r1");
    let r2 = fx.root("r2");
    std::fs::write(format!("{r1}/.mcp.json"), r#"{"mcpServers":{"p1":{"command":"x"}}}"#).unwrap();
    std::fs::write(format!("{r2}/.mcp.json"), r#"{"mcpServers":{"p2":{"command":"x"}}}"#).unwrap();
    let fake = Fake::codex();
    // Muyad 1 knows the roots and writes the cache.
    {
        let (a, b) = (r1.clone(), r2.clone());
        let r = rig(&fx, &fake, |c| c.roots = Arc::new(move || vec![a.clone(), b.clone()]));
        r.host.roots_pushed();
        let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
        let _ = inv(&mut app);
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        let reply = inv(&mut app);
        assert!(has_item(&reply, "claude", "mcp", "p1", &r1) && has_item(&reply, "claude", "mcp", "p2", &r2), "{reply}");
        assert!(r.host.wait_idle(Duration::from_secs(20)));
    }
    // Muyad 2: default roots source (this process's push), nothing pushed yet.
    let r = rig(&fx, &fake, |c| {
        c.roots = Arc::new(|| muya_core::workspace_roots::load_workspace_roots().unwrap_or_default());
    });
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    let served = inv(&mut app);
    assert!(has_item(&served, "claude", "mcp", "p1", &r1) && has_item(&served, "claude", "mcp", "p2", &r2), "served from the cache");
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let st = r.host.stats();
    assert!(st.scans_started >= 1);
    assert!(st.last_rescanned.iter().all(|(_, root)| root.is_empty()), "no root-scoped source before the first push: {:?}", st.last_rescanned);
    let again = inv(&mut app);
    assert!(has_item(&again, "claude", "mcp", "p1", &r1) && has_item(&again, "claude", "mcp", "p2", &r2), "kept");
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    // The app pushes a list without r2: the next revalidation drops r2's items.
    app.rpc("workspace.set_roots", &json!({"roots": [r1]}).to_string()).unwrap();
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let after = inv(&mut app);
    assert!(has_item(&after, "claude", "mcp", "p1", &r1), "{after}");
    assert!(!items(&after).iter().any(|i| i["root"] == r2.as_str()), "r2's items are gone: {after}");
    assert_eq!(after["roots"], json!([r1]));

    // The 5 s floor, injected as 300 ms.
    let fx2 = Fx::new("floor");
    fx2.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    let fake2 = Fake::codex();
    let r = rig(&fx2, &fake2, |c| c.floor = Duration::from_millis(300));
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    for _ in 0..11 {
        let _ = inv(&mut app);
    }
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let st = r.host.stats();
    assert_eq!(st.scans_started, 2, "the first scan and exactly 1 further scan for 10 requests inside one window");
    assert!(st.starts[1].duration_since(st.starts[0]) >= Duration::from_millis(300), "{:?}", st.starts[1].duration_since(st.starts[0]));
}

#[test]
fn inventory_generation_and_retry() {
    init_env();
    let fx = Fx::new("gen");
    let cfg_path = fx.h(".claude.json", r#"{"mcpServers":{"a":{"command":"npx"}}}"#);
    fx.h(".claude/settings.json", "{ this is not json");
    let fake = Fake::codex();
    let r = rig(&fx, &fake, |_| {});
    let mut app = App::connect(&r.m, muya_proto::PROTO_MINOR);
    let settle = |r: &Rig, app: &mut App| {
        assert!(r.host.wait_idle(Duration::from_secs(20)));
        inventory_events(app)
    };
    let _ = inv(&mut app);
    assert_eq!(settle(&r, &mut app), vec![json!({"generation": 1})]);
    let reply = inv(&mut app);
    assert_eq!(reply["generation"], 1);
    assert!(reply["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "parse-error"), "the malformed file is reported");

    // Unchanged files: generation stays, 0 events, 0 sources rescanned (the parse-error source included).
    assert!(settle(&r, &mut app).len() == 1, "still only the first event");
    assert_eq!(inv(&mut app)["generation"], 1);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert!(r.host.stats().last_rescanned.is_empty(), "{:?}", r.host.stats().last_rescanned);
    assert_eq!(inventory_events(&mut app).len(), 1);

    // A manual Refresh with unchanged files: generation 2 and 1 event.
    assert_eq!(app.rpc("resources.inventory_refresh", "{}").unwrap()["started"], true);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert_eq!(inventory_events(&mut app), vec![json!({"generation": 1}), json!({"generation": 2})]);
    assert_eq!(inv(&mut app)["generation"], 2);
    assert!(r.host.wait_idle(Duration::from_secs(20)));

    // The same content with a new mtime: the source is rescanned, the generation stays, no event.
    let same = std::fs::read(&cfg_path).unwrap();
    std::fs::write(&cfg_path, same).unwrap();
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert_eq!(r.host.stats().last_rescanned, vec![("claude:config".to_string(), String::new())]);
    assert_eq!(inv(&mut app)["generation"], 2);
    assert_eq!(inventory_events(&mut app).len(), 2, "no new event");
    assert!(r.host.wait_idle(Duration::from_secs(20)));

    // A content change: generation 3 and 1 event.
    std::fs::write(&cfg_path, r#"{"mcpServers":{"a":{"command":"npx"},"b":{"command":"node"}}}"#).unwrap();
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert_eq!(inventory_events(&mut app).len(), 3);
    let reply = inv(&mut app);
    assert_eq!(reply["generation"], 3);
    assert!(has_item(&reply, "claude", "mcp", "b", ""));
    assert!(r.host.wait_idle(Duration::from_secs(20)));

    // A new muyad on the same state directory reports generation 3 before any scan.
    {
        let gate = Gate::closed();
        let r2 = rig(&fx, &Fake::codex(), |c| c.gate = Some(gate.clone()));
        assert_eq!(r2.host.served_generation(), 3);
        let mut app2 = App::connect(&r2.m, muya_proto::PROTO_MINOR);
        assert_eq!(inv(&mut app2)["generation"], 3);
        gate.open();
        assert!(r2.host.wait_idle(Duration::from_secs(20)));
    }

    // A source whose runner timed out is run again without any file change; a parse-error source is not.
    fake.set(|_| CliResult::TimedOut);
    app.rpc("resources.inventory_refresh", "{}").unwrap();
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let before = fake.count();
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    let rescanned = r.host.stats().last_rescanned;
    assert!(rescanned.iter().any(|(id, _)| id == "codex:mcp:global"), "{rescanned:?}");
    assert!(fake.count() > before, "the runner was invoked again");
    assert!(!rescanned.iter().any(|(id, _)| id == "claude:settings:user"), "the parse-error source waits for its file: {rescanned:?}");
    // Its file changes: now it is rescanned.
    fx.h(".claude/settings.json", "{ still not json, but different");
    let _ = inv(&mut app);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert!(r.host.stats().last_rescanned.iter().any(|(id, _)| id == "claude:settings:user"));
}
