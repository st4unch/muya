use super::model::Snapshot;
use super::testkit::*;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;

fn s(v: Value) -> String {
    v.to_string()
}

fn plugin_dirs(fx: &Fx, bucket: &str, dirs: &[&str]) {
    for d in dirs {
        let name = d.split('~').next().unwrap();
        fx.h(&format!(".claude/plugins/synced/{bucket}/{d}/.claude-plugin/plugin.json"), &s(json!({"name": name})));
        fx.h(&format!(".claude/plugins/synced/{bucket}/{d}/skills/sk-{d}/SKILL.md"), "x");
    }
}

fn manifest(fx: &Fx, bucket: &str, plugins: Value) {
    fx.h(&format!(".claude/plugins/synced/{bucket}/manifest.json"), &s(json!({"plugins": plugins, "otherKey": "UNREAD"})));
}

fn rows<'a>(snap: &'a Snapshot, id: &str) -> Vec<&'a super::model::Item> {
    snap.items.iter().filter(|i| i.plugin_id == id).collect()
}

fn status<'a>(snap: &'a Snapshot, id: &str) -> &'a super::model::SourceStatus {
    snap.sources.iter().find(|x| x.id == id).unwrap()
}

#[test]
fn inventory_claude_synced() {
    let fx = Fx::new();
    plugin_dirs(&fx, "bk", &["a", "a~g1", "a~g2", "b"]);
    fx.h(".claude/plugins/synced/bk/a~g2/.mcp.json", &s(json!({"mcpServers": {"srv": {"command": "x"}}})));
    manifest(&fx, "bk", json!([{"name": "a", "generation": 2}, {"name": "b"}]));
    fx.h(".claude/plugins/synced/bk/a~g1/.mcp.json", &s(json!({"mcpServers": {"OLD": {"command": "x"}}})));
    let snap = fx.scan(&[]);
    let skill_names: Vec<_> = items(&snap, "claude", "skill").iter().map(|i| i.name.clone()).collect();
    assert_eq!(skill_names.len(), 2, "{skill_names:?}");
    assert!(skill_names.contains(&"sk-a~g2".to_string()) && skill_names.contains(&"sk-b".to_string()));
    assert!(!snap.items.iter().any(|i| i.name.contains("OLD")));
    let a = find(&snap, "claude", "plugin", "a");
    let b = find(&snap, "claude", "plugin", "b");
    assert_eq!((a.plugin_id.as_str(), a.origin.as_str(), a.state.as_str()), ("a@synced", "synced", "active"));
    assert_eq!((b.plugin_id.as_str(), b.origin.as_str()), ("b@synced", "synced"));
    let comp = find(&snap, "claude", "mcp", "plugin:a:srv");
    assert_eq!(comp.origin, "plugin");
    assert!(rows(&snap, "a@synced").iter().filter(|i| i.kind != "plugin").all(|i| i.origin == "plugin"));
    // false in user settings; the required mark undoes it.
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"a@synced": false}})));
    let snap = fx.scan(&[]);
    assert!(rows(&snap, "a@synced").iter().all(|i| i.state == "disabled"));
    manifest(&fx, "bk", json!([{"name": "a", "generation": 2, "installationPreference": "required"}, {"name": "b"}]));
    let snap = fx.scan(&[]);
    assert!(rows(&snap, "a@synced").iter().all(|i| i.state == "active"));
    manifest(&fx, "bk", json!([{"name": "a", "generation": 2}, {"name": "b"}]));
    fx.h(".claude/settings.json", &s(json!({"syncClaudeAiPlugins": false})));
    let snap = fx.scan(&[]);
    assert!(snap.items.iter().filter(|i| i.plugin_id.ends_with("@synced")).all(|i| i.state == "disabled"));
    // An active installed plugin of the same name overrides the synced copy, required or not.
    let inst = fx.h(".claude/plugins/cache/mk/b/1/.claude-plugin/plugin.json", &s(json!({"name": "b"})));
    let inst_dir = inst.parent().unwrap().parent().unwrap().to_string_lossy().into_owned();
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version": 2, "plugins": {"b@mk": [{"scope": "user", "installPath": inst_dir}]}})));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"b@mk": true}})));
    let snap = fx.scan(&[]);
    assert_eq!(rows(&snap, "b@synced").iter().find(|i| i.kind == "plugin").unwrap().state, "overridden");
    manifest(&fx, "bk", json!([{"name": "a", "generation": 2}, {"name": "b", "installationPreference": "required"}]));
    let snap = fx.scan(&[]);
    assert_eq!(rows(&snap, "b@synced").iter().find(|i| i.kind == "plugin").unwrap().state, "overridden");
    // The live folder is gone.
    std::fs::remove_dir_all(fx.home.join(".claude/plugins/synced/bk/a~g2")).unwrap();
    let snap = fx.scan(&[]);
    assert_eq!(rows(&snap, "a@synced").len(), 1);
    assert!(snap.warnings.iter().any(|w| w.code == "install-missing"));
}

#[test]
fn inventory_claude_synced_buckets() {
    // Skills bucket: 2 named of 3 folders.
    let fx = Fx::new();
    fx.h(".claude/skills/synced/sk/manifest.json", &s(json!({"skills": [{"name": "x"}, {"name": "y"}, {"name": "../x"}]})));
    for n in ["x", "y", "z"] {
        fx.h(&format!(".claude/skills/synced/sk/{n}/SKILL.md"), "x");
    }
    fx.h(".claude/skills/synced/sk/x.meta.json", "UNREAD-META");
    let snap = fx.scan(&[]);
    let syn: Vec<_> = snap.items.iter().filter(|i| i.origin == "synced").map(|i| i.name.clone()).collect();
    assert_eq!(syn, ["anthropic-skills:x", "anthropic-skills:y"]);
    assert!(!items(&snap, "claude", "skill").iter().any(|i| i.origin == "user"), "the synced folder is no user skill");
    fx.h(".claude/settings.json", &s(json!({"syncClaudeAiSkills": false})));
    let snap = fx.scan(&[]);
    assert!(snap.items.iter().filter(|i| i.origin == "synced").all(|i| i.state == "disabled"));
    // No manifest: partial with the layout code, rows unknown.
    let fx = Fx::new();
    fx.h(".claude/skills/synced/sk/x/SKILL.md", "x");
    let snap = fx.scan(&[]);
    let st = status(&snap, "claude:skills:synced");
    assert_eq!((st.status.as_str(), st.code.as_str()), ("partial", "synced-layout-unknown"));
    assert!(snap.items.iter().filter(|i| i.origin == "synced").all(|i| i.state == "unknown"));
    assert!(!snap.items.iter().filter(|i| i.origin == "synced").collect::<Vec<_>>().is_empty());
    assert!(!warn_codes(&snap).contains(&"synced-layout-unknown".to_string()));
    // Two buckets with one marker: only the first bucket, status ok, marker never opened.
    let fx = Fx::new();
    for b in ["first", "second"] {
        fx.h(&format!(".claude/skills/synced/{b}/manifest.json"), &s(json!({"skills": [{"name": format!("{b}-skill")}]})));
        fx.h(&format!(".claude/skills/synced/{b}/{b}-skill/SKILL.md"), "x");
    }
    let marker = fx.h(".claude/skills/synced/.bucket-first", "");
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o000)).unwrap();
    let snap = fx.scan(&[]);
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644)).unwrap();
    let syn: Vec<_> = snap.items.iter().filter(|i| i.origin == "synced").map(|i| i.name.clone()).collect();
    assert_eq!(syn, ["anthropic-skills:first-skill"]);
    assert_eq!(status(&snap, "claude:skills:synced").status, "ok");
    // No marker, two markers, a marker for a bucket that is not there.
    for markers in [&[][..], &["first", "second"][..], &["ghost"][..]] {
        let fx = Fx::new();
        for b in ["first", "second"] {
            fx.h(&format!(".claude/skills/synced/{b}/manifest.json"), &s(json!({"skills": [{"name": format!("{b}-skill")}]})));
            fx.h(&format!(".claude/skills/synced/{b}/{b}-skill/SKILL.md"), "x");
        }
        for m in markers {
            fx.h(&format!(".claude/skills/synced/.bucket-{m}"), "");
        }
        let snap = fx.scan(&[]);
        let st = status(&snap, "claude:skills:synced");
        assert_eq!((st.status.as_str(), st.code.as_str()), ("partial", "synced-layout-unknown"), "{markers:?}");
        assert!(snap.items.iter().filter(|i| i.origin == "synced").all(|i| i.state == "unknown"));
    }
    // One bucket without any marker is the live one; absent folders are missing.
    let fx = Fx::new();
    let snap = fx.scan(&[]);
    for id in ["claude:skills:synced", "claude:plugins:synced"] {
        assert_eq!(status(&snap, id).status, "missing");
    }
    assert!(snap.items.is_empty() && snap.warnings.is_empty());
    // A skills-directory plugin gives exactly one warning.
    let fx = Fx::new();
    fx.h(".claude/skills/sdp/.claude-plugin/plugin.json", "{}");
    fx.h(".claude/skills/sdp/SKILL.md", "x");
    let snap = fx.scan(&[]);
    assert_eq!(warn_codes(&snap), ["skills-dir-plugin-not-scanned"]);
    assert_eq!(find(&snap, "claude", "skill", "sdp").state, "active");
}
