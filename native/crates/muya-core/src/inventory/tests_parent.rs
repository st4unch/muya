use super::testkit::*;
use serde_json::json;
use std::os::unix::fs::symlink;

fn s(v: serde_json::Value) -> String {
    v.to_string()
}

fn g_fixture(fx: &Fx) -> (String, String) {
    let g = fx.base.join("G");
    std::fs::create_dir_all(g.join(".git")).unwrap();
    fx.w("G/.claude/skills/s/SKILL.md", "x");
    fx.w("G/.claude/commands/c.md", "x");
    fx.w("G/.claude/agents/a.md", "x");
    fx.w("G/.claude/settings.json", &s(json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "/opt/x.sh"}]}]}})));
    fx.w("G/.mcp.json", &s(json!({"mcpServers": {"gm": {"command": "g"}}})));
    let y = fx.root("G/x/y");
    (g.to_string_lossy().into_owned(), y)
}

fn rows_of<'a>(snap: &'a super::model::Snapshot, kind: &str, root: &str) -> Vec<&'a super::model::Item> {
    snap.items.iter().filter(|i| i.tool == "claude" && i.kind == kind && i.root == root && i.origin == "project").collect()
}

#[test]
fn inventory_parent_folders() {
    let fx = Fx::new();
    let (g, y) = g_fixture(&fx);
    let snap = fx.scan(&[y.clone()]);
    for (kind, name) in [("skill", "s"), ("command", "c"), ("agent", "a")] {
        let rows = rows_of(&snap, kind, &y);
        assert_eq!(rows.len(), 1, "{kind}");
        assert_eq!(rows[0].name, name);
        assert!(rows[0].diagnostics.contains(&"from-parent-folder".to_string()));
        assert!(rows[0].source_path.starts_with(&g), "{}", rows[0].source_path);
    }
    assert!(items(&snap, "claude", "hook").is_empty());
    assert!(items(&snap, "claude", "mcp").is_empty());
    // G pushed as well: one row per root, none flagged for G itself.
    let snap = fx.scan(&[y.clone(), g.clone()]);
    assert_eq!(rows_of(&snap, "skill", &y).len(), 1);
    let own = rows_of(&snap, "skill", &g);
    assert_eq!(own.len(), 1);
    assert!(own[0].diagnostics.is_empty());
    // `.git` as a file in G/x stops the walk there; G is not read.
    let fx2 = Fx::new();
    let (_, y2) = g_fixture(&fx2);
    fx2.w("G/x/.git", "gitdir: elsewhere");
    let snap = fx2.scan(&[y2.clone()]);
    assert!(rows_of(&snap, "skill", &y2).is_empty() && rows_of(&snap, "agent", &y2).is_empty());
    // A root with no `.git` on its path reads only its own containers.
    let fx3 = Fx::new();
    fx3.w("N/.claude/skills/s/SKILL.md", "x");
    let n = fx3.root("N/x");
    fx3.w("N/x/.claude/skills/own/SKILL.md", "x");
    let snap = fx3.scan(&[n.clone()]);
    let skills: Vec<_> = rows_of(&snap, "skill", &n).iter().map(|i| i.name.clone()).collect();
    assert_eq!(skills, ["own"]);
    // The nearer agent wins.
    let fx4 = Fx::new();
    let (_, y4) = g_fixture(&fx4);
    fx4.w("G/x/.claude/agents/n.md", "x");
    fx4.w("G/.claude/agents/n.md", "x");
    let snap = fx4.scan(&[y4.clone()]);
    let n_rows: Vec<_> = rows_of(&snap, "agent", &y4).into_iter().filter(|i| i.name == "n").collect();
    assert_eq!(n_rows.len(), 2);
    let near = n_rows.iter().find(|i| i.source_path.contains("G/x/.claude")).unwrap();
    let far = n_rows.iter().find(|i| !i.source_path.contains("G/x/.claude")).unwrap();
    assert_eq!((near.state.as_str(), far.state.as_str()), ("active", "overridden"));
    // A new skill in G flips the fingerprint of that root's project-files source.
    let (mut sc, _) = fx4.scanner();
    sc.refresh(Some(&[y4.clone()]));
    fx4.w("G/.claude/skills/new/SKILL.md", "x");
    let report = sc.revalidate(Some(&[y4.clone()]));
    assert_eq!(report.rescanned, [("claude:files:project".to_string(), y4.clone())]);
}

#[test]
fn inventory_parent_folders_links() {
    let fx = Fx::new();
    let (g, y) = g_fixture(&fx);
    let outside = fx.base.join("outside");
    std::fs::create_dir_all(outside.join("out-skill")).unwrap();
    std::fs::write(outside.join("out-skill/SKILL.md"), "---\ndescription: SENTINEL-DESC\n---\n").unwrap();
    std::fs::write(fx.base.join("G/.env"), "SENTINEL-ENV").unwrap();
    symlink(outside.join("out-skill"), fx.base.join("G/.claude/skills/out")).unwrap();
    std::fs::create_dir_all(outside.join("empty-folder")).unwrap();
    symlink(outside.join("empty-folder"), fx.base.join("G/.claude/skills/noskill")).unwrap();
    symlink(fx.base.join("G/.env"), fx.base.join("G/.claude/agents/env.md")).unwrap();
    std::fs::create_dir_all(outside.join("cmds")).unwrap();
    std::fs::write(outside.join("cmds/z.md"), "SENTINEL-CMD").unwrap();
    symlink(outside.join("cmds"), fx.base.join("G/.claude/commands/linked")).unwrap();
    let snap = fx.scan(&[y.clone()]);
    for name in ["out", "noskill"] {
        let r = find(&snap, "claude", "skill", name);
        assert!(r.diagnostics.contains(&"symlink-escape".to_string()), "{name}");
        assert!(r.file.is_empty() && r.description.is_empty(), "{name}");
    }
    let env = find(&snap, "claude", "agent", "env");
    assert!(env.diagnostics.contains(&"symlink-escape".to_string()) && env.file.is_empty());
    assert!(!snap.items.iter().any(|i| i.kind == "command" && i.name.contains("linked")));
    assert_eq!(snap.warnings.iter().filter(|w| w.code == "path-escape").count(), 1);
    assert!(!serde_json::to_string(&snap).unwrap().contains("SENTINEL"));
    let a = find(&snap, "claude", "agent", "a");
    assert_eq!(std::path::Path::new(&a.file), std::fs::canonicalize(fx.base.join("G/.claude/agents/a.md")).unwrap());
    assert!(a.source_path.starts_with(&g) || a.source_path.contains("/G/"));
}

#[test]
fn inventory_parent_folders_same_container() {
    let fx = Fx::new();
    let (_, y) = g_fixture(&fx);
    // The repository root's skills folder is the user's skills folder.
    std::fs::remove_dir_all(fx.base.join("G/.claude/skills")).unwrap();
    fx.h(".claude/skills/u/SKILL.md", "x");
    symlink(fx.home.join(".claude/skills"), fx.base.join("G/.claude/skills")).unwrap();
    let snap = fx.scan(&[y.clone()]);
    assert!(rows_of(&snap, "skill", &y).is_empty());
    assert_eq!(items(&snap, "claude", "skill").len(), 1);
    // A folder link inside `~/.claude/skills` keeps its file and description.
    let fx = Fx::new();
    let outside = fx.base.join("shared/lnk");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("SKILL.md"), "---\ndescription: shared desc\n---\n").unwrap();
    std::fs::create_dir_all(fx.home.join(".claude/skills")).unwrap();
    symlink(&outside, fx.home.join(".claude/skills/lnk")).unwrap();
    let snap = fx.scan(&[]);
    let r = find(&snap, "claude", "skill", "lnk");
    assert!(r.diagnostics.is_empty() && !r.file.is_empty());
    assert_eq!(r.description, "shared desc");
}
