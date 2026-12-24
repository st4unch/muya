//! The MCP Skills extension over the installed skills (SEP-2640).
use muya_core::inventory::model::{Item, Snapshot};
use muya_core::inventory::skills::answer;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

fn skill(dir: &Path, folder: &str, tool: &str, head: &str) -> Item {
    let d = dir.join(folder);
    std::fs::create_dir_all(d.join("references")).unwrap();
    std::fs::write(d.join("SKILL.md"), format!("---\n{head}\n---\nBody")).unwrap();
    Item { id: format!("{tool}:{folder}"), tool: tool.into(), name: folder.into(), kind: "skill".into(), state: "active".into(), file: d.join("SKILL.md").display().to_string(), ..Default::default() }
}

#[test]
fn skills_are_listed_and_read_as_the_extension_wants_them() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().canonicalize().unwrap();
    let a = skill(&dir, "notes", "claude", "name: notes\ndescription: >\n  Two\n  lines\nmetadata: {level: 3}");
    std::fs::write(dir.join("notes/references/a b.md"), "more").unwrap();
    std::fs::write(dir.join("notes/logo.png"), [0xff, 0xd8, 0]).unwrap();
    for f in [".env", "credentials.json", "server.key", "cert.PEM"] {
        std::fs::write(dir.join("notes").join(f), "SECRET=1").unwrap();
    }
    std::fs::write(dir.join("outside.md"), "outside").unwrap();
    std::os::unix::fs::symlink(dir.join("outside.md"), dir.join("notes/link.md")).unwrap();
    let mut items = vec![a, skill(&dir, "own", "codex", "name: own\ndescription: x"), skill(&dir, "broken", "claude", "name: broken"), skill(&dir, "odd", "claude", "name: Odd Name\ndescription: x")];
    let mut project = skill(&dir, "project", "claude", "name: project\ndescription: x");
    project.root = dir.display().to_string();
    let mut off = skill(&dir, "off", "claude", "name: off\ndescription: x");
    off.state = "disabled".into();
    items.extend([project, off]);
    let mut s = Snapshot { items, ..Default::default() };

    // Not what the client has itself, a project's, a disabled one, or one without a proper head.
    let l = answer(&s, "codex", "skills/list", &json!({})).unwrap();
    let all = l["skills"].as_array().unwrap();
    assert_eq!((all.len(), l.get("nextCursor")), (1, None), "{l}");
    let e = &all[0];
    assert_eq!(e["frontmatter"], json!({"name": "notes", "description": "Two lines\n", "metadata": {"level": 3}}));
    let uri = e["uri"].as_str().unwrap();
    assert!(uri.starts_with("skill://claude/") && uri.ends_with("/notes/SKILL.md"));
    let files = e["resources"].as_array().unwrap();
    assert_eq!(files.len(), 3, "no hidden file, no key and no link: {files:?}");
    for f in files {
        let c = answer(&s, "codex", "resources/read", f).unwrap()["contents"][0].clone();
        assert_eq!(c["uri"], f["uri"]);
        if let Some(text) = c["text"].as_str() {
            let d: String = Sha256::digest(text).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!((f["digest"].as_str().unwrap(), f["size"].as_u64().unwrap()), (format!("sha256:{d}").as_str(), text.len() as u64));
        } else {
            assert_eq!((&c["blob"], &c["mimeType"]), (&json!("/9gA"), &json!("image/png")));
        }
    }
    assert_eq!(answer(&s, "codex", "skills/get", &json!({"uri": uri})).unwrap()["skill"], *e);
    let root = uri.strip_suffix("SKILL.md").unwrap();
    for bad in [format!("{root}.env"), format!("{root}server.key"), format!("{root}credentials.json"), format!("{root}link.md"), format!("{root}../outside.md"), format!("{root}%2e%2e/outside.md"), root.into(), "skill://x/y/SKILL.md".into(), "/etc/hosts".into(), String::new()] {
        for m in ["resources/read", "skills/get"] {
            assert_eq!(answer(&s, "codex", m, &json!({"uri": bad})).unwrap_err().0, -32002, "{m} {bad}");
        }
    }

    // In pages.
    s.items = (0..45).map(|i| skill(&dir, &format!("s{i:02}"), "claude", &format!("name: s{i:02}\ndescription: x"))).collect();
    let first = answer(&s, "", "skills/list", &Value::Null).unwrap();
    let second = answer(&s, "", "skills/list", &json!({"cursor": first["nextCursor"]})).unwrap();
    assert_eq!((first["skills"].as_array().unwrap().len(), second["skills"].as_array().unwrap().len(), second.get("nextCursor")), (40, 5, None));
    assert_eq!(answer(&s, "", "skills/list", &json!({"cursor": "x"})).unwrap_err().0, -32602);
}

/// Muya's own guides reach every client: by the extension, and by the resource tools.
#[test]
fn muyas_own_guides_are_served_without_an_install() {
    use muya_core::inventory::{discovery, own};
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().canonicalize().unwrap();
    let found = Snapshot { items: vec![skill(&dir, "notes", "claude", "name: notes\ndescription: x")], ..Default::default() };
    let s = own::added(&found, &dir.join("own"), false).unwrap();
    let names = |client: &str, s: &Snapshot| -> Vec<String> {
        answer(s, client, "skills/list", &json!({})).unwrap()["skills"].as_array().unwrap().iter().map(|e| e["frontmatter"]["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names("codex", &s), ["muya-agents", "muya-mcp", "notes"]);
    assert_eq!(names("claude", &s), ["muya-agents", "muya-mcp"]);

    let hits = discovery::search(&s, json!({"query": "subagent", "provider": "muya"})).unwrap();
    assert_eq!(hits["items"][0]["id"], "muya:skill:muya-agents", "{hits}");
    let r = discovery::read(&s, json!({"id": "muya:skill:muya-agents"})).unwrap();
    assert!(r["resource"]["document"].as_str().unwrap().contains("run_crew"));

    // A changed copy is put right, and one that is right is left alone.
    let file = dir.join("own/muya-agents/SKILL.md");
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, "changed").unwrap();
    own::added(&found, &dir.join("own"), false).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), good);
    let written = std::fs::metadata(&file).unwrap().modified().unwrap();
    own::added(&found, &dir.join("own"), false).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written);

    // Claude with Muya's plugin has the same guides already; a background agent cannot start agents.
    let mut plugin = skill(&dir, "p", "claude", "name: muya-mcp\ndescription: x");
    plugin.name = "muya-mcp:muya-mcp".into();
    let with = own::added(&Snapshot { items: vec![plugin], ..Default::default() }, &dir.join("own"), false).unwrap();
    assert_eq!(names("claude", &with), ["muya-agents"]);
    assert_eq!(names("codex", &own::added(&found, &dir.join("own"), true).unwrap()), ["muya-mcp", "notes"]);
}
