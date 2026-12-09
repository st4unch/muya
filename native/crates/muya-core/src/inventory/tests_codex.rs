use super::model::Snapshot;
use super::scanner::Scanner;
use super::testkit::*;
use super::tools::CliResult;
use serde_json::{json, Value};
use std::sync::Arc;

fn s(v: Value) -> String {
    v.to_string()
}

fn mcp_row(name: &str, enabled: bool) -> Value {
    json!({"name": name, "enabled": enabled, "disabled_reason": null, "auth_status": "unsupported",
           "transport": {"type": "stdio", "command": "npx", "args": ["SECRET-ARG"], "env": {"K": "SECRET-ENV"}}, "startup_timeout_sec": null})
}

fn status<'a>(snap: &'a Snapshot, id: &str, root: &str) -> &'a super::model::SourceStatus {
    snap.sources.iter().find(|x| x.id == id && x.root == root).unwrap()
}

#[test]
fn inventory_codex() {
    let fx = Fx::new();
    fx.shim("codex", 0);
    fx.h(".codex/config.toml", "[mcp_servers.u]\ncommand = \"x\"\n[mcp_servers.u.env]\nK = \"SECRET-TOML\"\n[mcp_servers.off]\n[agents.x]\n[hooks.PreToolUse]\n[hooks.state.y]\ntrusted = true\n");
    fx.h(".codex/hooks.json", &s(json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "/opt/u.sh"}]}]}})));
    fx.h(".codex/skills/cs/SKILL.md", "x");
    let r1 = fx.root("r1");
    let r2 = fx.root("r2");
    fx.w("r1/.codex/config.toml", "[mcp_servers.rp]\n");
    fx.w("r1/.codex/hooks.json", &s(json!({"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "/opt/r.sh"}]}]}})));
    let home = fx.home.to_string_lossy().into_owned();
    let r1c = r1.clone();
    let runner = Canned::new(move |_, args, cwd| {
        let body = if args[0] == "plugin" {
            json!({"installed": [{"name": "cp", "pluginId": "cp@m", "enabled": true}, {"name": "cq", "pluginId": "cq@m", "enabled": false}], "available": [{"name": "avail", "pluginId": "avail@m"}]})
        } else if cwd.to_string_lossy() == home {
            json!([mcp_row("u", true), mcp_row("off", false), mcp_row("nohdr", true)])
        } else {
            assert_eq!(cwd.to_string_lossy(), r1c);
            json!([mcp_row("u", true), mcp_row("rp", true), mcp_row("rq", true)])
        };
        CliResult::Ok(body.to_string().into_bytes())
    });
    let mut sc = Scanner::new(fx.config(), Arc::new(runner.clone()));
    sc.refresh(Some(&[r1.clone(), r2.clone()]));
    let snap = sc.snapshot().unwrap().clone();
    assert_eq!(runner.count(), 3, "global mcp, plugins, and the one root with .codex");
    assert!(!runner.log.lock().unwrap().iter().any(|(_, cwd)| *cwd == r2));
    let mcp = |name: &str| items(&snap, "codex", "mcp").into_iter().filter(|i| i.name == name).collect::<Vec<_>>();
    let (u, off, nohdr) = (&mcp("u")[0].clone(), &mcp("off")[0].clone(), &mcp("nohdr")[0].clone());
    assert_eq!((u.origin.as_str(), u.state.as_str()), ("user", "active"));
    assert_eq!((off.origin.as_str(), off.state.as_str()), ("user", "disabled"));
    assert_eq!((nohdr.origin.as_str(), nohdr.state.as_str()), ("unknown", "active"));
    assert_eq!(mcp("u").len(), 1, "a root reply equal to the global one adds nothing");
    let (rp, rq) = (&mcp("rp")[0], &mcp("rq")[0]);
    assert_eq!((rp.origin.as_str(), rp.root.as_str()), ("project", r1.as_str()));
    assert_eq!((rq.origin.as_str(), rq.root.as_str()), ("unknown", r1.as_str()));
    let plugins: Vec<_> = items(&snap, "codex", "plugin").iter().map(|p| (p.name.clone(), p.state.clone())).collect();
    assert_eq!(plugins, [("cp".to_string(), "active".to_string()), ("cq".to_string(), "disabled".to_string())]);
    let hook_events: Vec<_> = items(&snap, "codex", "hook").iter().map(|h| (h.event.clone(), h.root.clone())).collect();
    for want in [("Stop", ""), ("PreToolUse", r1.as_str())] {
        assert!(hook_events.contains(&(want.0.to_string(), want.1.to_string())), "{want:?} in {hook_events:?}");
    }
    assert!(items(&snap, "codex", "agent").iter().any(|a| a.name == "x"));
    assert!(items(&snap, "codex", "hook").iter().any(|h| h.event == "PreToolUse" && h.root.is_empty()));
    assert!(!snap.items.iter().any(|i| i.name == "y" || i.event == "state"));
    assert!(items(&snap, "codex", "skill").iter().any(|k| k.name == "cs"));
    let st = status(&snap, "codex:config.toml", "");
    assert_eq!((st.status.as_str(), st.code.as_str()), ("partial", "codex-config-headers-only"));
    assert!(!serde_json::to_string(&snap).unwrap().contains("SECRET"));
    let codex = snap.tools.iter().find(|t| t.tool == "codex").unwrap();
    assert!(codex.installed && codex.version == "1.2.3");
}

#[test]
fn inventory_codex_degraded() {
    let fx = Fx::new();
    fx.h(".codex/config.toml", "[mcp_servers.real]\ncommand = \"x\"\nnotes = \"\"\"\n[mcp_servers.fake]\n\"\"\"\n[mcp_servers.after]\n");
    let (mut sc, runner) = fx.scanner();
    sc.refresh(Some(&[]));
    let snap = sc.snapshot().unwrap().clone();
    let codex = snap.tools.iter().find(|t| t.tool == "codex").unwrap();
    assert!(!codex.installed);
    let names: Vec<_> = items(&snap, "codex", "mcp").iter().map(|i| (i.name.clone(), i.state.clone())).collect();
    assert_eq!(names, [("after".to_string(), "unknown".to_string()), ("real".to_string(), "unknown".to_string())]);
    let st = status(&snap, "codex:mcp:global", "");
    assert_eq!((st.status.as_str(), st.code.as_str()), ("missing", "cli-missing"));
    assert_eq!(runner.count(), 0);
    // A binary whose --version exits 126 is not installed either.
    fx.shim("codex", 126);
    let mut sc = Scanner::new(fx.config(), Arc::new(runner.clone()));
    sc.refresh(Some(&[]));
    assert!(!sc.snapshot().unwrap().tools.iter().find(|t| t.tool == "codex").unwrap().installed);
    assert_eq!(runner.count(), 0);
}

#[test]
fn inventory_codex_last_good() {
    let fx = Fx::new();
    fx.shim("codex", 0);
    fx.h(".codex/config.toml", "[mcp_servers.extra]\n[mcp_servers.a]\n");
    let ok_two = || CliResult::Ok(json!([mcp_row("a", true), mcp_row("b", false)]).to_string().into_bytes());
    let runner = Canned::new(move |_, args, _| if args[0] == "plugin" { CliResult::Ok(b"{\"installed\":[]}".to_vec()) } else { ok_two() });
    let mut sc = Scanner::new(fx.config(), Arc::new(runner.clone()));
    sc.refresh(Some(&[]));
    let good: Vec<_> = items(sc.snapshot().unwrap(), "codex", "mcp").iter().map(|i| (i.name.clone(), i.origin.clone(), i.state.clone())).collect();
    assert_eq!(good.len(), 2);
    let cases: Vec<(&str, Box<dyn Fn(&Arc<Canned>) + '_>, &str)> = vec![
        ("timeout", Box::new(|r: &Arc<Canned>| r.set(|_, _, _| CliResult::TimedOut)), "timeout"),
        ("failed", Box::new(|r: &Arc<Canned>| r.set(|_, _, _| CliResult::Failed)), "cli-failed"),
        ("garbage", Box::new(|r: &Arc<Canned>| r.set(|_, _, _| CliResult::Ok(b"nope".to_vec()))), "wrong-type"),
    ];
    for (label, arm, code) in cases {
        arm(&runner);
        sc.refresh(Some(&[]));
        let snap = sc.snapshot().unwrap();
        let rows: Vec<_> = items(snap, "codex", "mcp");
        assert_eq!(rows.len(), 2, "{label}");
        assert!(rows.iter().all(|r| r.stale), "{label}");
        let now: Vec<_> = rows.iter().map(|i| (i.name.clone(), i.origin.clone(), i.state.clone())).collect();
        assert_eq!(now, good, "{label}");
        let st = status(snap, "codex:mcp:global", "");
        assert_eq!((st.status.as_str(), st.code.as_str()), ("stale", code), "{label}");
        assert!(!snap.items.iter().any(|i| i.name == "extra"), "no header names while rows are kept");
    }
    // No binary at all.
    std::fs::remove_file(fx.bin.join("codex")).unwrap();
    sc.refresh(Some(&[]));
    let snap = sc.snapshot().unwrap();
    let rows = items(snap, "codex", "mcp");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.stale));
    let now: Vec<_> = rows.iter().map(|i| (i.name.clone(), i.origin.clone(), i.state.clone())).collect();
    assert_eq!(now, good, "cli-missing");
    let st = status(snap, "codex:mcp:global", "");
    assert_eq!((st.status.as_str(), st.code.as_str()), ("stale", "cli-missing"));
    // A new instance built from the cache still serves them.
    let cache = sc.to_cache();
    let sc2 = Scanner::from_cache(fx.config(), Arc::new(runner.clone()), &cache).unwrap();
    let cached: Vec<_> = items(sc2.snapshot().unwrap(), "codex", "mcp");
    assert_eq!(cached.len(), 2);
    assert!(cached.iter().all(|r| r.stale));
    let cached_keys: Vec<_> = cached.iter().map(|i| (i.name.clone(), i.origin.clone(), i.state.clone())).collect();
    assert_eq!(cached_keys, good);
    // A timed-out source is retried by the next revalidation without any file change.
    fx.shim("codex", 0);
    runner.set(|_, _, _| CliResult::TimedOut);
    let mut sc3 = Scanner::from_cache(fx.config(), Arc::new(runner.clone()), &cache).unwrap();
    sc3.refresh(Some(&[]));
    let before = runner.count();
    let report = sc3.revalidate(Some(&[]));
    assert!(report.rescanned.iter().any(|r| r.0 == "codex:mcp:global") && runner.count() > before);
    // A success replaces them.
    runner.set(|_, args, _| if args[0] == "plugin" { CliResult::Ok(b"{\"installed\":[]}".to_vec()) } else { CliResult::Ok(json!([mcp_row("a", true)]).to_string().into_bytes()) });
    sc3.refresh(Some(&[]));
    let rows = items(sc3.snapshot().unwrap(), "codex", "mcp");
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].stale);
    assert_eq!(status(sc3.snapshot().unwrap(), "codex:mcp:global", "").status, "ok");
}

#[test]
fn inventory_opencode() {
    let fx = Fx::new();
    fx.h(".config/opencode/opencode.jsonc", "{\n // user config\n \"mcp\": {\n  \"servers\": {\"nested\": {\"type\": \"remote\", \"url\": \"https://n.example/x?k=SECRET\"}},\n  \"flat\": {\"type\": \"local\", \"command\": [\"/bin/y -k SECRET\", \"z\"], \"enabled\": false},\n  \"off\": {\"command\": [\"q\"], \"disabled\": true,},\n },\n \"agent\": {\"cfg-agent\": {}},\n \"plugin\": [\"some-plugin@1.0.0\"],\n /* trailing */\n}\n");
    fx.h(".config/opencode/agents/oa.md", "---\ndescription: oa\n---\n");
    fx.h(".config/opencode/agent/older.md", "x");
    fx.h(".config/opencode/commands/oc.md", "x");
    fx.h(".config/opencode/skills/osk/SKILL.md", "x");
    fx.h(".config/opencode/plugins/pl.ts", "x");
    let r = fx.root("r");
    fx.w("r/opencode.json", &s(json!({"mcp": {"proj": {"command": ["p"]}}})));
    fx.w("r/.opencode/opencode.json", &s(json!({"mcp": {"servers": {"proj2": {"url": "https://p.example"}}}})));
    fx.w("r/.opencode/agents/pa.md", "x");
    let snap = fx.scan(&[r.clone()]);
    let mcp: Vec<_> = items(&snap, "opencode", "mcp").iter().map(|i| (i.name.clone(), i.origin.clone(), i.state.clone(), i.root.clone())).collect();
    let want = |n: &str, o: &str, st: &str, root: &str| (n.to_string(), o.to_string(), st.to_string(), root.to_string());
    for w in [want("nested", "user", "active", ""), want("flat", "user", "disabled", ""), want("off", "user", "disabled", ""), want("proj", "project", "active", &r), want("proj2", "project", "active", &r)] {
        assert!(mcp.contains(&w), "{w:?} in {mcp:?}");
    }
    assert_eq!(find(&snap, "opencode", "mcp", "nested").url_host, "https://n.example");
    assert_eq!(find(&snap, "opencode", "mcp", "flat").command, "y");
    for (kind, name, origin) in [("agent", "oa", "user"), ("agent", "older", "user"), ("agent", "pa", "project"), ("agent", "cfg-agent", "user"), ("command", "oc", "user"), ("skill", "osk", "user"), ("plugin", "pl", "user"), ("plugin", "some-plugin@1.0.0", "user")] {
        assert_eq!(find(&snap, "opencode", kind, name).origin, origin, "{name}");
    }
    assert!(!serde_json::to_string(&snap).unwrap().contains("SECRET"));
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    // No config anywhere.
    let fx = Fx::new();
    let r = fx.root("r");
    let snap = fx.scan(&[r.clone()]);
    for (id, root) in [("opencode:config:user", ""), ("opencode:config:project", r.as_str())] {
        let st = status(&snap, id, root);
        assert_eq!((st.status.as_str(), st.code.as_str()), ("missing", "config-not-found"), "{id}");
    }
    assert!(items(&snap, "opencode", "mcp").is_empty() && snap.warnings.is_empty());
}
