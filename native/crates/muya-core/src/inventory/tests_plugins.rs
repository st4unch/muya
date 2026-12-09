use super::model::Snapshot;
use super::testkit::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn s(v: Value) -> String {
    v.to_string()
}

/// Installs `name@mk` under the cache and returns its installPath.
fn install(fx: &Fx, name: &str, version: &str, manifest: Option<Value>, files: &[(&str, String)]) -> String {
    let dir = format!(".claude/plugins/cache/mk/{name}/{version}");
    if let Some(m) = manifest {
        fx.h(&format!("{dir}/.claude-plugin/plugin.json"), &s(m));
    }
    for (rel, body) in files {
        fx.h(&format!("{dir}/{rel}"), body);
    }
    std::fs::create_dir_all(fx.home.join(&dir)).unwrap();
    fx.home.join(&dir).to_string_lossy().into_owned()
}

fn installed(fx: &Fx, version: i64, plugins: Value) {
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version": version, "plugins": plugins})));
}

fn catalog(fx: &Fx, entries: Value) {
    let loc = fx.home.join(".claude/plugins/marketplaces/mk");
    fx.w(&format!("{}/.claude-plugin/marketplace.json", loc.display()), &s(json!({"plugins": entries})));
    fx.h(".claude/plugins/known_marketplaces.json", &s(json!({"mk": {"installLocation": loc.to_string_lossy()}})));
}

fn plugin<'a>(snap: &'a Snapshot, name: &str) -> &'a super::model::Item {
    find(snap, "claude", "plugin", name)
}

fn comps<'a>(snap: &'a Snapshot, id: &str) -> Vec<&'a super::model::Item> {
    snap.items.iter().filter(|i| i.plugin_id == id && i.kind != "plugin").collect()
}

#[test]
fn inventory_claude_plugins() {
    let fx = Fx::new();
    let pa = install(&fx, "pa", "1", Some(json!({"name": "pa"})), &[(".mcp.json", s(json!({"mcpServers": {"sa": {"command": "a"}}})))]);
    let pb = install(&fx, "pb", "1", Some(json!({
        "name": "pb",
        "mcpServers": {"inline": {"command": "i"}},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "${CLAUDE_PLUGIN_ROOT}/h.sh"}]}]}
    })), &[
        (".mcp.json", s(json!({"mcpServers": {"file-srv": {"command": "f"}}}))),
        ("hooks/hooks.json", s(json!({"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "/opt/p.sh"}]}]}}))),
        ("h.sh", "x".into()),
    ]);
    let pc = install(&fx, "pc", "1", Some(json!({"name": "pc", "defaultEnabled": true})), &[]);
    let pd = install(&fx, "pd", "1", Some(json!({"name": "pd", "defaultEnabled": false})), &[]);
    let pe = install(&fx, "pe", "1", Some(json!({"name": "pe", "mcpServers": ["./bundle.mcpb"]})), &[]);
    for stale in ["pb/0.5", "ghost/1", "ghost2/1"] {
        fx.h(&format!(".claude/plugins/cache/mk/{stale}/.mcp.json"), &s(json!({"mcpServers": {"STALE": {"command": "x"}}})));
    }
    installed(&fx, 2, json!({
        "pa@mk": [{"scope": "user", "installPath": pa}],
        "pb@mk": [{"scope": "user", "installPath": pb}],
        "pc@mk": [{"scope": "user", "installPath": pc}],
        "pd@mk": [{"scope": "user", "installPath": pd}],
        "pe@mk": [{"scope": "user", "installPath": pe}]
    }));
    catalog(&fx, json!([{"name": "pb"}, {"name": "pc", "defaultEnabled": false}, {"name": "pd"}, {"name": "pe"}]));
    let x = fx.root("x");
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"pa@mk": false}})));
    fx.w("x/.claude/settings.local.json", &s(json!({"enabledPlugins": {"pb@mk": false}})));
    let snap = fx.scan(&[x.clone()]);
    assert!(!snap.items.iter().any(|i| i.name.contains("STALE")));
    assert_eq!(items(&snap, "claude", "plugin").len(), 5);
    assert_eq!(plugin(&snap, "pa").state, "disabled");
    assert_eq!(comps(&snap, "pa@mk").iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["disabled"]);
    let pb_row = plugin(&snap, "pb");
    assert_eq!(pb_row.state, "active");
    assert_eq!(pb_row.root_states.get(&x).map(String::as_str), Some("disabled"));
    for c in comps(&snap, "pb@mk") {
        assert_eq!(c.root_states.get(&x).map(String::as_str), Some("disabled"), "{}", c.name);
    }
    let names: Vec<_> = comps(&snap, "pb@mk").iter().map(|c| c.name.clone()).collect();
    for n in ["plugin:pb:inline", "plugin:pb:file-srv"] {
        assert!(names.contains(&n.to_string()), "{n}");
    }
    let hook_events: Vec<_> = comps(&snap, "pb@mk").iter().filter(|c| c.kind == "hook").map(|c| c.event.clone()).collect();
    assert_eq!(hook_events.len(), 2, "{hook_events:?}");
    assert_eq!(plugin(&snap, "pc").state, "unknown", "the catalog default wins over the manifest");
    assert_eq!(plugin(&snap, "pd").state, "unknown");
    let bundle = find(&snap, "claude", "mcp", "plugin:pe:bundle");
    assert_eq!(bundle.transport, "bundle");
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    // With neither level naming a plugin, a readable catalog entry without default leaves it active.
    std::fs::remove_file(fx.home.join(".claude/settings.json")).unwrap();
    std::fs::remove_file(fx.base.join("x/.claude/settings.local.json")).unwrap();
    let snap = fx.scan(&[]);
    assert_eq!(plugin(&snap, "pa").state, "active", "a readable catalog without an entry counts as no catalog value");
    assert_eq!(plugin(&snap, "pb").state, "active");
}

#[test]
fn inventory_plugin_edges() {
    // Escape, missing, no manifest, version.
    let fx = Fx::new();
    let outside = fx.base.join("outside/ea");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join(".mcp.json"), s(json!({"mcpServers": {"leak": {"command": "x"}}}))).unwrap();
    let link = fx.home.join(".claude/plugins/cache/ea-link");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let missing = fx.home.join(".claude/plugins/cache/mk/gone/1").to_string_lossy().into_owned();
    let bare = install(&fx, "bare", "1", None, &[("skills/bs/SKILL.md", "x".into()), (".mcp.json", s(json!({"mcpServers": {"bm": {"command": "b"}}})))]);
    installed(&fx, 3, json!({
        "ea@mk": [{"scope": "user", "installPath": link.to_string_lossy()}],
        "gone@mk": [{"scope": "user", "installPath": missing}],
        "bare@mk": [{"scope": "user", "installPath": bare}]
    }));
    catalog(&fx, json!([{"name": "ea"}, {"name": "gone"}, {"name": "bare"}]));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"bare@mk": true}})));
    let snap = fx.scan(&[]);
    assert!(comps(&snap, "ea@mk").is_empty() && comps(&snap, "gone@mk").is_empty());
    assert!(!snap.items.iter().any(|i| i.name.contains("leak")));
    let mut codes = warn_codes(&snap);
    codes.sort();
    assert_eq!(codes, ["install-missing", "path-escape", "unknown-format-version"]);
    assert_eq!(comps(&snap, "bare@mk").len(), 2);
    assert_eq!(plugin(&snap, "ea").state, "active");
    // Top-level enabledPlugins in the install file changes nothing.
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version": 2, "enabledPlugins": {"bare@mk": false}, "plugins": {"bare@mk": [{"scope": "user", "installPath": bare}]}})));
    let snap = fx.scan(&[]);
    assert_eq!(plugin(&snap, "bare").state, "active");
    assert!(snap.warnings.is_empty());

    // Missing catalog: exactly one warning, unknown only for the unnamed plugin.
    let fx = Fx::new();
    let p1 = install(&fx, "n1", "1", Some(json!({"name": "n1"})), &[]);
    let p2 = install(&fx, "n2", "1", Some(json!({"name": "n2"})), &[]);
    installed(&fx, 2, json!({"n1@mk": [{"scope": "user", "installPath": p1}], "n2@mk": [{"scope": "user", "installPath": p2}]}));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"n2@mk": true}})));
    let snap = fx.scan(&[]);
    assert_eq!(warn_codes(&snap), ["catalog-unreadable"]);
    assert_eq!(plugin(&snap, "n1").state, "unknown");
    assert_eq!(plugin(&snap, "n2").state, "active");
    // Three plugins of a claude.ai-only marketplace, all named: no warning.
    let fx = Fx::new();
    let mut recs = serde_json::Map::new();
    let mut en = serde_json::Map::new();
    for n in ["w1", "w2", "w3"] {
        let p = install(&fx, n, "1", Some(json!({"name": n})), &[]);
        recs.insert(format!("{n}@cai"), json!([{"scope": "user", "installPath": p}]));
        en.insert(format!("{n}@cai"), json!(true));
    }
    installed(&fx, 2, Value::Object(recs));
    fx.h(".claude/plugins/known_marketplaces_claudeai.json", &s(json!({"cai": {}})));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": en})));
    let snap = fx.scan(&[]);
    assert!(snap.warnings.is_empty());
    assert_eq!(items(&snap, "claude", "plugin").len(), 3);

    // Scopes and project paths.
    let fx = Fx::new();
    let (x, y) = (fx.root("x"), fx.root("y"));
    let unpushed = fx.root("unpushed");
    let u = install(&fx, "u", "1", Some(json!({"name": "u"})), &[]);
    let pj = install(&fx, "pj", "1", Some(json!({"name": "pj"})), &[("skills/k/SKILL.md", "x".into())]);
    let np = install(&fx, "np", "1", Some(json!({"name": "np"})), &[]);
    let up = install(&fx, "up", "1", Some(json!({"name": "up"})), &[]);
    let two = install(&fx, "two", "1", Some(json!({"name": "two"})), &[]);
    let ce = install(&fx, "ce", "1", Some(json!({"name": "ce"})), &[]);
    installed(&fx, 2, json!({
        "u@mk": [{"scope": "user", "installPath": u}, {"scope": "project", "projectPath": x, "installPath": u}],
        "pj@mk": [{"scope": "project", "projectPath": x, "installPath": pj}],
        "np@mk": [{"scope": "project", "installPath": np}],
        "up@mk": [{"scope": "project", "projectPath": unpushed, "installPath": up}],
        "two@mk": [{"scope": "project", "projectPath": x, "installPath": two}, {"scope": "project", "projectPath": y, "installPath": two}],
        "ce@mk": [{"scope": "user", "installPath": ce}]
    }));
    catalog(&fx, json!([{"name": "u"}, {"name": "pj"}, {"name": "np"}, {"name": "up"}, {"name": "two"}]));
    let snap = fx.scan(&[x.clone(), y.clone()]);
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    assert_eq!(items(&snap, "claude", "plugin").iter().filter(|p| p.plugin_id == "u@mk").count(), 1);
    let two_rows: BTreeMap<_, _> = items(&snap, "claude", "plugin").into_iter().filter(|p| p.plugin_id == "two@mk").map(|p| (p.root.clone(), p.plugin_scope.clone())).collect();
    assert_eq!(two_rows.len(), 2);
    assert!(two_rows.contains_key(&x) && two_rows.contains_key(&y));
    let pj_row = plugin(&snap, "pj");
    assert_eq!((pj_row.root.as_str(), pj_row.plugin_scope.as_str()), (x.as_str(), "project"));
    let skill = comps(&snap, "pj@mk").into_iter().find(|c| c.kind == "skill").unwrap();
    assert_eq!((skill.root.as_str(), skill.plugin_scope.as_str()), (x.as_str(), "project"));
    assert_eq!(plugin(&snap, "up").root, unpushed);
    let np_row = plugin(&snap, "np");
    assert_eq!((np_row.root.as_str(), np_row.plugin_scope.as_str()), ("", "project"));
    for i in snap.items.iter().filter(|i| i.plugin_id.ends_with("@mk")) {
        assert!(!i.plugin_scope.is_empty(), "{} lacks pluginScope", i.name);
    }
    assert_eq!(plugin(&snap, "ce").state, "active", "a readable catalog without an entry leaves it active");
}

#[test]
fn inventory_state_post_pass() {
    let fx = Fx::new();
    let p = install(&fx, "pp", "1", Some(json!({"name": "pp"})), &[(".mcp.json", s(json!({"mcpServers": {"srv": {"command": "x"}}}))), ("commands/pc.md", "x".into())]);
    installed(&fx, 2, json!({"pp@mk": [{"scope": "user", "installPath": p}]}));
    catalog(&fx, json!([{"name": "pp"}]));
    let r = fx.root("proj");
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"pp@mk": true}})));
    fx.h(".claude.json", &s(json!({"projects": {r.clone(): {"disabledMcpServers": []}}})));
    let (mut sc, _) = fx.scanner();
    sc.refresh(Some(&[r.clone()]));
    assert!(comps(sc.snapshot().unwrap(), "pp@mk").iter().all(|c| c.state == "active"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"pp@mk": false}})));
    let report = sc.revalidate(Some(&[r.clone()]));
    assert_eq!(report.rescanned, [("claude:settings:user".to_string(), String::new())]);
    let snap = sc.snapshot().unwrap();
    assert_eq!(plugin(snap, "pp").state, "disabled");
    assert!(comps(snap, "pp@mk").iter().all(|c| c.state == "disabled"));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"pp@mk": true}})));
    sc.revalidate(Some(&[r.clone()]));
    assert_eq!(plugin(sc.snapshot().unwrap(), "pp").state, "active");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.h(".claude.json", &s(json!({"projects": {r.clone(): {"disabledMcpServers": ["plugin:pp:srv"]}}})));
    let report = sc.revalidate(Some(&[r.clone()]));
    assert_eq!(report.rescanned, [("claude:config".to_string(), String::new())]);
    let srv = find(sc.snapshot().unwrap(), "claude", "mcp", "plugin:pp:srv");
    assert_eq!(srv.root_states.get(&r).map(String::as_str), Some("disabled"));
}

#[test]
fn inventory_plugin_shapes() {
    let fx = Fx::new();
    let root_skill = install(&fx, "rs", "1", Some(json!({"name": "rs"})), &[("SKILL.md", "---\ndescription: root skill\n---\n".into())]);
    let dot = install(&fx, "dot", "1", Some(json!({"name": "dot", "skills": ["."]})), &[("one/SKILL.md", "x".into()), ("two/SKILL.md", "x".into()), ("skills/three/SKILL.md", "x".into())]);
    let cmds = install(&fx, "cm", "1", Some(json!({"name": "cm", "commands": {
        "status": {"source": "./cmds/status.md", "description": "s"},
        "about": {"content": "SENTINEL-CONTENT-BODY", "description": "a"}
    }})), &[("cmds/status.md", "x".into())]);
    let ce = install(&fx, "ce", "1", Some(json!({"name": "ce"})), &[("skills/own/SKILL.md", "x".into())]);
    let proj = fx.root("proj");
    let ps = install(&fx, "ps", "1", Some(json!({"name": "ps"})), &[(".mcp.json", s(json!({"mcpServers": {"psrv": {"command": "x"}}})))]);
    installed(&fx, 2, json!({
        "rs@mk": [{"scope": "user", "installPath": root_skill}],
        "dot@mk": [{"scope": "user", "installPath": dot}],
        "cm@mk": [{"scope": "user", "installPath": cmds}],
        "ce@mk": [{"scope": "user", "installPath": ce}],
        "ps@mk": [{"scope": "project", "projectPath": proj, "installPath": ps}]
    }));
    catalog(&fx, json!([{"name": "rs"}, {"name": "dot"}, {"name": "cm"}, {"name": "ce", "skills": ["./extra"]}, {"name": "ps"}]));
    let snap = fx.scan(&[proj.clone()]);
    let skills = |id: &str| comps(&snap, id).into_iter().filter(|c| c.kind == "skill").map(|c| c.name.clone()).collect::<Vec<_>>();
    assert_eq!(skills("rs@mk"), ["rs"]);
    let mut dot_skills = skills("dot@mk");
    dot_skills.sort();
    assert_eq!(dot_skills, ["one", "three", "two"]);
    let status = find(&snap, "claude", "command", "cm:status");
    let about = find(&snap, "claude", "command", "cm:about");
    assert!(!status.file.is_empty() && about.file.is_empty());
    assert!(!serde_json::to_string(&snap).unwrap().contains("SENTINEL"));
    assert!(plugin(&snap, "ce").diagnostics.contains(&"marketplace-entry-components".to_string()));
    assert!(skills("ce@mk").is_empty(), "a catalog skills key replaces the plugin's own skills folder");
    assert!(!snap.items.iter().any(|i| i.kind == "skill" && i.name == "own"));
    assert_eq!(find(&snap, "claude", "mcp", "plugin:ps:psrv").state, "unknown");
}
