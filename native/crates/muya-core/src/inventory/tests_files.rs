use super::testkit::*;
use serde_json::json;

fn s(v: serde_json::Value) -> String {
    v.to_string()
}

fn state_in(i: &super::model::Item, root: &str) -> String {
    i.root_states.get(root).cloned().unwrap_or_else(|| i.state.clone())
}

#[test]
fn inventory_claude_hooks() {
    let fx = Fx::new();
    let a = fx.h(".claude/hooks/a.sh", "#!/bin/sh");
    fx.h(".claude/hooks/orphan.sh", "#!/bin/sh");
    fx.h(".claude/hooks/sub/inner.sh", "#!/bin/sh");
    fx.h(".claude/hooks/old.sh.bak", "x");
    fx.h(".claude/hooks/new.sh.example", "x");
    fx.h(".claude/settings.json", &s(json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
        {"type": "command", "command": "bash \"$HOME/.claude/hooks/a.sh\" --flag"},
        {"type": "command", "command": a.to_string_lossy(), "args": ["SECRET-ARG"]},
        {"type": "http", "url": "https://h.example/path?token=SECRET-Q", "headers": {"X": "SECRET-H"}},
        {"type": "mcp_tool", "server": "srv", "tool": "tl"},
        {"type": "prompt", "prompt": "SECRET-P"},
        {"type": "agent"},
        {"type": "weird"},
        {"type": "command", "command": "bash $HOME/.claude/hooks/gone.sh"}
    ]}]}})));
    let snap = fx.scan(&[]);
    let hooks = items(&snap, "claude", "hook");
    let handlers: Vec<_> = hooks.iter().filter(|h| h.handler_type != "").collect();
    assert_eq!(handlers.len(), 8);
    assert!(handlers.iter().all(|h| h.event == "PreToolUse" && h.matcher == "Bash"));
    let types: Vec<&str> = handlers.iter().map(|h| h.handler_type.as_str()).collect();
    for t in ["command", "http", "mcp_tool", "prompt", "agent", "unknown"] {
        assert!(types.contains(&t), "{t}");
    }
    assert_eq!(handlers.iter().filter(|h| h.script == "a.sh").count(), 2);
    let missing: Vec<_> = handlers.iter().filter(|h| h.diagnostics.contains(&"missing-script".to_string())).collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].script, "gone.sh");
    let http = handlers.iter().find(|h| h.handler_type == "http").unwrap();
    assert_eq!(http.url_host, "https://h.example");
    let mt = handlers.iter().find(|h| h.handler_type == "mcp_tool").unwrap();
    assert_eq!((mt.mcp_server.as_str(), mt.mcp_tool.as_str()), ("srv", "tl"));
    let files: Vec<_> = hooks.iter().filter(|h| h.state == "unreferenced").collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].script, "orphan.sh");
    assert!(files[0].file.ends_with("orphan.sh"));
    assert!(!snap.items.iter().any(|i| i.name.contains("inner") || i.name.ends_with(".bak") || i.name.ends_with(".example")));
    assert!(!serde_json::to_string(&snap).unwrap().contains("SECRET"));
}

#[test]
fn a_file_that_a_hook_only_names_is_not_shown_as_its_command() {
    let fx = Fx::new();
    let file = fx.h("private/token-file", "x");
    let script = fx.h("scripts/run.js", "x");
    fx.h(".claude/settings.json", &s(json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": format!("curl --netrc-file {} https://example.com", file.display())},
        {"type": "command", "command": format!("node --no-warnings {} --key x", script.display())}
    ]}]}})));
    let hits = super::discovery::search(&fx.scan(&[]), json!({"kind": "hook", "query": "Stop"})).unwrap();
    let mut shown: Vec<_> = hits["items"].as_array().unwrap().iter().map(|i| i["command"].as_str().unwrap().to_string()).collect();
    shown.sort();
    assert_eq!(shown, ["curl", "~/scripts/run.js"]);
}

#[test]
fn hook_search_and_read_show_the_matcher_and_safe_script_path() {
    let fx = Fx::new();
    let fake_key = &format!("sk-test{}", "1234567890".repeat(3));
    let script = fx.h(&format!("scripts/{fake_key}/check.sh"), "#!/bin/sh");
    fx.h(".claude/settings.json", &s(json!({"hooks": {"PreToolUse": [
        {"matcher": format!("Bash|{fake_key}"), "hooks": [
            {"type": "command", "command": format!("bash \"{}\" --token NOT-A-DISPLAY-VALUE", script.display())}
        ]}
    ]}})));
    let snap = fx.scan(&[]);
    let hit = super::discovery::search(&snap, json!({"kind": "hook", "query": "Bash"})).unwrap();
    assert_eq!(hit["total"], 1);
    let row = &hit["items"][0];
    let read = super::discovery::read(&snap, json!({"id": row["id"]})).unwrap();
    for result in [row, &read["resource"]] {
        assert_eq!(result["matcher"], "Bash|[masked]");
        assert_eq!(result["command"], "~/scripts/[masked]/check.sh");
        assert!(!result.to_string().contains(fake_key) && !result.to_string().contains("NOT-A-DISPLAY-VALUE"));
    }
}

#[test]
fn inventory_claude_managed() {
    let fx = Fx::new();
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"plug@mk": false}})));
    fx.w("managed/managed-settings.json", &s(json!({
        "enabledPlugins": {"plug@mk": true},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "/opt/stop.sh"}]}]},
        "managedMcpServers": {"ms": {"command": "m"}}
    })));
    fx.w("managed/managed-settings.d/10.json", &s(json!({"hooks": {"Notification": [{"hooks": [{"type": "command", "command": "/opt/n.sh"}]}]}})));
    fx.w("managed/.claude/skills/msk/SKILL.md", "---\ndescription: managed skill\n---\n");
    let inst = fx.h(".claude/plugins/cache/mk/plug/1/.claude-plugin/plugin.json", &s(json!({"name": "plug"})));
    let inst_dir = inst.parent().unwrap().parent().unwrap().to_string_lossy().into_owned();
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version":2,"plugins":{"plug@mk":[{"scope":"user","installPath":inst_dir}]}})));
    let snap = fx.scan(&[]);
    assert_eq!(find(&snap, "claude", "plugin", "plug").state, "active", "managed true wins over user false");
    for (kind, name) in [("hook", "Stop"), ("hook", "Notification"), ("mcp", "ms"), ("skill", "msk")] {
        assert_eq!(find(&snap, "claude", kind, name).origin, "managed", "{name}");
    }
    // managed-mcp.json blocks every non-managed server.
    fx.h(".claude.json", &s(json!({"mcpServers": {"u1": {"command": "x"}}})));
    fx.w("managed/managed-mcp.json", &s(json!({"mcpServers": {"mm": {"command": "m"}}})));
    let snap = fx.scan(&[]);
    assert_eq!(find(&snap, "claude", "mcp", "u1").state, "blocked");
    assert_eq!(find(&snap, "claude", "mcp", "mm").state, "active");
    assert_eq!(find(&snap, "claude", "mcp", "ms").state, "active");
    // The combined state-order case.
    let p = fx.root("p");
    fx.h(".claude.json", &s(json!({
        "mcpServers": {"u1": {"command": "x"}},
        "projects": {p.clone(): {"mcpServers": {"u1": {"command": "l"}, "pj": {"command": "l"}}, "disabledMcpServers": ["u1"]}}
    })));
    fx.w("p/.mcp.json", &s(json!({"mcpServers": {"pj": {"command": "j"}}})));
    let snap = fx.scan(&[p.clone()]);
    let user_u1 = snap.items.iter().find(|i| i.name == "u1" && i.origin == "user").unwrap();
    assert_eq!(state_in(user_u1, &p), "blocked");
    std::fs::remove_file(fx.managed.join("managed-mcp.json")).unwrap();
    let snap = fx.scan(&[p.clone()]);
    let user_u1 = snap.items.iter().find(|i| i.name == "u1" && i.origin == "user").unwrap();
    assert_eq!(state_in(user_u1, &p), "disabled");
    let pj = snap.items.iter().find(|i| i.name == "pj" && i.origin == "project").unwrap();
    assert_eq!(pj.state, "overridden");
    // A policy key marks claude:mcp partial.
    fx.h(".claude/settings.json", &s(json!({"deniedMcpServers": [{"serverName": "x"}]})));
    let snap = fx.scan(&[]);
    let src = snap.sources.iter().find(|x| x.id == "claude:mcp").unwrap();
    assert_eq!((src.status.as_str(), src.code.as_str()), ("partial", "mcp-policy-not-evaluated"));
    assert!(!warn_codes(&snap).contains(&"mcp-policy-not-evaluated".to_string()));
    // Managed directory absent.
    std::fs::remove_dir_all(&fx.managed).unwrap();
    let snap = fx.scan(&[]);
    assert!(snap.items.iter().all(|i| i.origin != "managed"));
    for id in ["claude:settings:managed", "claude:mcp:managed", "claude:files:managed"] {
        assert_eq!(snap.sources.iter().find(|x| x.id == id).unwrap().status, "missing", "{id}");
    }
}

#[test]
fn inventory_claude_file_kinds() {
    let fx = Fx::new();
    let root = fx.root("proj");
    let long = "d".repeat(300);
    fx.h(".claude/skills/us/SKILL.md", &format!("---\nname: us\ndescription: {long}\n---\nbody"));
    fx.h(".claude/agents/ua.md", "---\nname: ua\ndescription: user agent\nmcpServers:\n  x:\n    command: SECRET-INLINE\n---\n");
    fx.h(".claude/commands/frontend/component.md", "---\ndescription: c\n---\n");
    fx.h(".claude/commands/top.md", "top");
    fx.w("proj/.claude/skills/ps/SKILL.md", "x");
    fx.w("proj/.claude/agents/pa.md", "x");
    fx.w("proj/.claude/commands/pc.md", "x");
    let (mut sc, _) = fx.scanner();
    sc.refresh(Some(&[root.clone(), fx.home.to_string_lossy().into_owned()]));
    let snap = sc.snapshot().unwrap().clone();
    let us = items(&snap, "claude", "skill").into_iter().filter(|i| i.name == "us").collect::<Vec<_>>();
    assert_eq!(us.len(), 1, "HOME pushed as a root lists each user skill once");
    assert_eq!(us[0].origin, "user");
    assert_eq!(us[0].description.chars().count(), 200);
    let ua = find(&snap, "claude", "agent", "ua");
    assert!(ua.diagnostics.contains(&"inline-mcp-servers".to_string()));
    assert!(items(&snap, "claude", "mcp").is_empty());
    assert_eq!(find(&snap, "claude", "command", "frontend:component").origin, "user");
    for (kind, name) in [("skill", "ps"), ("agent", "pa"), ("command", "pc")] {
        let i = find(&snap, "claude", kind, name);
        assert_eq!((i.origin.as_str(), i.root.as_str()), ("project", root.as_str()), "{name}");
    }
    for i in snap.items.iter().filter(|i| matches!(i.kind.as_str(), "skill" | "agent" | "command")) {
        assert!(std::fs::metadata(&i.file).is_ok_and(|m| m.is_file()), "{} file {}", i.name, i.file);
    }
    let ids: std::collections::HashSet<_> = snap.items.iter().map(|i| i.id.clone()).collect();
    assert_eq!(ids.len(), snap.items.len(), "ids are unique");
    let (mut sc2, _) = fx.scanner();
    sc2.refresh(Some(&[root, fx.home.to_string_lossy().into_owned()]));
    let again: Vec<_> = sc2.snapshot().unwrap().items.iter().map(|i| i.id.clone()).collect();
    let first: Vec<_> = snap.items.iter().map(|i| i.id.clone()).collect();
    assert_eq!(first, again, "ids are stable across scans");
    assert!(!serde_json::to_string(&snap).unwrap().contains("SECRET"));
}

#[test]
fn inventory_tolerates_drift() {
    let fx = Fx::new();
    let good = fx.root("good");
    fx.w("good/.mcp.json", &s(json!({"mcpServers": {"ok": {"command": "x", "newKey": [1, 2]}}, "unknownTop": true})));
    let wrong = fx.root("wrong");
    fx.w("wrong/.mcp.json", &s(json!({"mcpServers": "a string"})));
    let trunc = fx.root("trunc");
    fx.w("trunc/.mcp.json", "{\"mcpServers\": {\"a\": {");
    let empty = fx.root("empty");
    fx.w("empty/.mcp.json", "");
    let big = fx.root("big");
    fx.w("big/.mcp.json", &" ".repeat(8 * 1024 * 1024 + 1));
    let nokey = fx.root("nokey");
    fx.w("nokey/.mcp.json", &s(json!({"other": 1})));
    let roots = vec![good, wrong, trunc, empty, big, nokey];
    let snap = fx.scan(&roots);
    assert!(snap.items.iter().any(|i| i.name == "ok"), "readable items survive");
    let mut codes = warn_codes(&snap);
    codes.sort();
    assert_eq!(codes, ["container-missing", "parse-error", "parse-error", "too-large", "wrong-type"]);
    let v = serde_json::to_value(&snap.warnings).unwrap();
    for w in v.as_array().unwrap() {
        let mut keys: Vec<_> = w.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["code", "path", "source"]);
    }
}

#[test]
fn inventory_walk_bounds() {
    // Symlink loop.
    let fx = Fx::new();
    fx.h(".claude/commands/a.md", "x");
    std::os::unix::fs::symlink(fx.home.join(".claude/commands"), fx.home.join(".claude/commands/loop")).unwrap();
    let snap = fx.scan(&[]);
    assert_eq!(warn_codes(&snap).iter().filter(|c| *c == "walk-truncated").count(), 1);
    // Deeper than 4 levels.
    let fx = Fx::new();
    fx.h(".claude/commands/a/b/c/d/ok.md", "x");
    fx.h(".claude/commands/a/b/c/d/e/deep.md", "x");
    let snap = fx.scan(&[]);
    assert_eq!(warn_codes(&snap).iter().filter(|c| *c == "walk-truncated").count(), 1);
    assert!(snap.items.iter().any(|i| i.name == "a:b:c:d:ok"));
    assert!(!snap.items.iter().any(|i| i.name.ends_with("deep")));
    // 2001 entries.
    let fx = Fx::new();
    for i in 0..2001 {
        fx.h(&format!(".claude/commands/f{i:04}.md"), "");
    }
    let snap = fx.scan(&[]);
    assert_eq!(warn_codes(&snap).iter().filter(|c| *c == "walk-truncated").count(), 1);
    assert_eq!(items(&snap, "claude", "command").len(), 2000);
}

#[test]
fn inventory_skill_rules() {
    let fx = Fx::new();
    fx.h(".claude/skills/readme-only/README.md", "x");
    fx.h(".claude/skills/lower/skill.md", "x");
    fx.h(".claude/skills/upper/SKILL.md", "x");
    fx.h(".claude/skills/anthropic-skills/SKILL.md", "x");
    fx.h(".claude/skills/s-name-only/SKILL.md", "x");
    fx.h(".claude/skills/a/SKILL.md", "x");
    fx.h(".claude/skills/us/SKILL.md", "x");
    fx.h(".claude/skills/po/SKILL.md", "x");
    fx.h(".claude/skills/dup/SKILL.md", "x");
    fx.h(".claude/commands/dup.md", "x");
    let mut overrides = serde_json::Map::new();
    for n in ["c1", "c2", "c3", "c4", "c5", "dir:c6"] {
        overrides.insert(n.to_string(), json!("off"));
    }
    for n in ["a", "b"] {
        overrides.insert(format!("anthropic-skills:{n}"), json!("off"));
    }
    for i in 0..10 {
        overrides.insert(format!("anthropic-skills:zz{i}"), json!("off"));
    }
    overrides.insert("c".into(), json!("off"));
    overrides.insert("s-name-only".into(), json!("name-only"));
    overrides.insert("po".into(), json!("off"));
    overrides.insert("us2".into(), json!("off"));
    for c in ["c1", "c2", "c3", "c4", "c5"] {
        fx.h(&format!(".claude/commands/{c}.md"), "x");
    }
    fx.h(".claude/commands/dir/c6.md", "x");
    fx.h(".claude/skills/synced/bk/manifest.json", &s(json!({"skills": [{"name": "a"}, {"name": "b"}, {"name": "c"}]})));
    for n in ["a", "b", "c", "extra"] {
        fx.h(&format!(".claude/skills/synced/bk/{n}/SKILL.md"), "x");
    }
    let plug = fx.h(".claude/plugins/cache/mk/pl/1/skills/us2/SKILL.md", "x");
    let plug_dir = plug.parent().unwrap().parent().unwrap().parent().unwrap().to_string_lossy().into_owned();
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version":2,"plugins":{"pl@mk":[{"scope":"user","installPath":plug_dir}]}})));
    fx.h(".claude/settings.json", &s(json!({"skillOverrides": overrides, "enabledPlugins": {"pl@mk": true}})));
    let x = fx.root("x");
    fx.w("x/.claude/settings.local.json", &s(json!({"skillOverrides": {"us": "off"}})));
    fx.w("x/.claude/settings.json", &s(json!({"skillOverrides": {"po": "on", "ps": "off"}})));
    fx.w("x/.claude/skills/ps/SKILL.md", "x");
    let snap = fx.scan(&[x.clone()]);
    assert!(!snap.items.iter().any(|i| i.name == "readme-only" || i.name == "anthropic-skills"));
    let lower = find(&snap, "claude", "skill", "lower");
    assert_eq!(lower.diagnostics, ["skill-file-case"]);
    assert!(find(&snap, "claude", "skill", "upper").diagnostics.is_empty());
    for c in ["c1", "c2", "c3", "c4", "c5", "dir:c6"] {
        assert_eq!(find(&snap, "claude", "command", c).state, "disabled", "{c}");
    }
    for n in ["a", "b"] {
        assert_eq!(find(&snap, "claude", "skill", &format!("anthropic-skills:{n}")).state, "disabled");
    }
    assert_eq!(find(&snap, "claude", "skill", "anthropic-skills:c").state, "unknown");
    assert_eq!(snap.items.iter().filter(|i| i.origin == "synced").count(), 3);
    assert!(!snap.items.iter().any(|i| i.name.contains("zz")));
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    assert_eq!(snap.items.iter().find(|i| i.name == "a" && i.origin == "user").unwrap().state, "active");
    assert_eq!(find(&snap, "claude", "skill", "s-name-only").state, "active");
    let us = find(&snap, "claude", "skill", "us");
    assert_eq!((us.state.as_str(), us.root_states.get(&x).map(String::as_str)), ("active", Some("disabled")));
    let po = find(&snap, "claude", "skill", "po");
    assert_eq!((po.state.as_str(), po.root_states.get(&x).map(String::as_str)), ("disabled", Some("active")));
    assert_eq!(find(&snap, "claude", "skill", "ps").state, "disabled");
    let plug_skill = snap.items.iter().find(|i| i.name == "us2" && i.origin == "plugin").unwrap();
    assert_eq!(plug_skill.state, "active");
    let cmd = snap.items.iter().find(|i| i.kind == "command" && i.name == "dup").unwrap();
    assert_eq!(cmd.state, "overridden");
    assert_eq!(snap.items.iter().find(|i| i.kind == "skill" && i.name == "dup").unwrap().state, "active");
    fx.h(".claude/settings.json", &s(json!({"skillOverrides": {"dup": "off"}})));
    let snap = fx.scan(&[]);
    assert_eq!(snap.items.iter().find(|i| i.kind == "command" && i.name == "dup").unwrap().state, "disabled");
    assert_eq!(snap.items.iter().find(|i| i.kind == "skill" && i.name == "dup").unwrap().state, "disabled");
}
