use super::names::{self, HookBase};
use super::testkit::*;
use serde_json::json;

fn s(v: serde_json::Value) -> String {
    v.to_string()
}

#[test]
fn inventory_command_names() {
    let fx = Fx::new();
    let root = fx.root("r");
    for f in ["a.sh", "a.py", "a b.sh"] {
        fx.w(&format!("r/{f}"), "x");
    }
    let gone_dir = fx.root("r/sub");
    let project = HookBase { home: fx.home.clone(), project: Some(fx.base.join("r")), plugin: None };
    let user = HookBase { home: fx.home.clone(), project: None, plugin: None };
    let long = "a".repeat(129);
    let cases: Vec<(String, &HookBase, &str, bool)> = vec![
        ("A=1 B=2 ./a.sh".into(), &project, "a.sh", false),
        ("env A=1 ./a.sh".into(), &project, "a.sh", false),
        ("bash -o X a.sh".into(), &project, "a.sh", false),
        ("uv run --with X a.py".into(), &project, "a.py", false),
        ("bash -c \"echo x\"".into(), &project, "", false),
        ("node -e \"x\"".into(), &project, "", false),
        ("python3 -m mod".into(), &project, "", false),
        ("curl -H X https://h/p".into(), &project, "", false),
        ("\"./a b.sh\"".into(), &project, "", false),
        ("./a.sh | tee /x".into(), &project, "a.sh", false),
        ("$(curl x)".into(), &project, "", false),
        (format!("bash {}/gone.sh", gone_dir), &project, "gone.sh", true),
        ("bash gone.sh".into(), &project, "", false),
        ("./a.sh".into(), &user, "", false),
    ];
    for (cmd, base, want, missing) in cases {
        let got = names::hook_script(&cmd, base, &mut Vec::new());
        assert_eq!(got.name, want, "{cmd}");
        assert_eq!(got.missing, missing, "{cmd}");
        assert!(got.name.len() <= 128 && got.name.chars().all(|c| c.is_ascii_alphanumeric() || "._@+-".contains(c)));
        assert!(!got.name.contains('X'));
    }
    let exec = names::hook_exec("/bin/x", &project);
    assert_eq!(exec.name, "x");
    assert_eq!(names::program_name("/bin/x --token t"), "x");
    assert_eq!(names::program_name("K=v npx"), "npx");
    assert_eq!(names::program_name("/bin/y -k t"), "y");
    assert_eq!(names::program_name(&long), "");
    assert_eq!(names::program_token("/bin/x --token t"), "/bin/x");
    assert_eq!(names::url_host("https://u:p@h.example:8443/p?q=1#f"), "https://h.example:8443");
    assert_eq!(names::url_host("not a url"), "");
    let _ = root;
}

#[test]
fn inventory_claude_user_mcps() {
    let fx = Fx::new();
    let mut servers = serde_json::Map::new();
    for i in 0..8 {
        servers.insert(format!("url{i}"), json!({"type":"http","url":format!("https://u{i}.example/p/secret?k=v"),"headers":{"A":"b"}}));
    }
    for i in 0..3 {
        servers.insert(format!("cmd{i}"), json!({"command":format!("/usr/local/bin/tool{i}"),"args":["--x"],"env":{"K":"v"}}));
    }
    fx.h(".claude.json", &s(json!({"mcpServers": servers})));
    let snap = fx.scan(&[]);
    let mcps = items(&snap, "claude", "mcp");
    assert_eq!(mcps.len(), 11);
    assert!(mcps.iter().all(|m| m.origin == "user"));
    let urls: Vec<_> = mcps.iter().filter(|m| m.name.starts_with("url")).collect();
    assert_eq!(urls.len(), 8);
    for u in urls {
        assert!(u.url_host.starts_with("https://u") && u.url_host.ends_with(".example"), "{}", u.url_host);
        assert!(u.command.is_empty());
    }
    for c in mcps.iter().filter(|m| m.name.starts_with("cmd")) {
        assert_eq!(c.command, format!("tool{}", &c.name[3..]));
        assert!(c.url_host.is_empty());
    }
}

#[test]
fn inventory_claude_scope_state() {
    let fx = Fx::new();
    let r1 = fx.root("r1");
    let r2 = fx.root("r2");
    let parent = fx.root("par");
    let child = fx.root("par/child");
    fx.h(".claude.json", &s(json!({
        "mcpServers": {"u1": {"command":"x"}, "shared": {"command":"y"}, "ps": {"command":"z"}},
        "projects": {
            r1.clone(): {
                "mcpServers": {"shared": {"command":"l"}, "loc": {"command":"l"}},
                "disabledMcpServers": ["u1", "m1", "plugin:plug:ps", "loc"],
                "enabledMcpjsonServers": ["pa"],
                "disabledMcpjsonServers": ["pb"]
            },
            parent.clone(): {"mcpServers": {"pk": {"command":"k"}}}
        }
    })));
    fx.w("managed/managed-settings.json", &s(json!({"managedMcpServers": {"m1": {"command":"m"}}})));
    fx.h(".claude/settings.json", &s(json!({"enabledPlugins": {"plug@mk": true}})));
    let inst = fx.h(".claude/plugins/cache/mk/plug/1/.mcp.json", &s(json!({"mcpServers": {"ps": {"command":"p"}}})));
    let inst_dir = inst.parent().unwrap().to_string_lossy().into_owned();
    fx.h(".claude/plugins/installed_plugins.json", &s(json!({"version":2,"plugins":{"plug@mk":[{"scope":"user","installPath":inst_dir}]}})));
    fx.w(&format!("{}/.mcp.json", r1), &s(json!({"mcpServers": {"u1": {"command":"q"}, "pa": {"command":"a"}, "pb": {"command":"b"}, "pc": {"command":"c"}}})));
    let (mut sc, _) = {
        let mut cfg = fx.config();
        cfg.managed = fx.managed.clone();
        let runner = Canned::new(|_, _, _| super::tools::CliResult::Failed);
        (super::scanner::Scanner::new(cfg, std::sync::Arc::new(runner.clone())), runner)
    };
    sc.refresh(Some(&[r1.clone(), r2.clone(), child.clone()]));
    let snap = sc.snapshot().unwrap().clone();
    let user_u1 = snap.items.iter().find(|i| i.name == "u1" && i.origin == "user").unwrap();
    assert_eq!(user_u1.state, "active");
    assert_eq!(user_u1.root_states.get(&r1).map(String::as_str), Some("disabled"));
    assert!(!user_u1.root_states.contains_key(&r2));
    let m1 = find(&snap, "claude", "mcp", "m1");
    assert_eq!((m1.origin.as_str(), m1.state.as_str()), ("managed", "active"));
    assert_eq!(m1.root_states.get(&r1).map(String::as_str), Some("disabled"));
    let ps = find(&snap, "claude", "mcp", "plugin:plug:ps");
    assert_eq!(ps.state, "active");
    assert_eq!(ps.root_states.get(&r1).map(String::as_str), Some("disabled"));
    let loc = find(&snap, "claude", "mcp", "loc");
    assert_eq!((loc.origin.as_str(), loc.root.as_str(), loc.state.as_str()), ("local", r1.as_str(), "disabled"));
    let proj_u1 = snap.items.iter().find(|i| i.name == "u1" && i.origin == "project").unwrap();
    assert_eq!(proj_u1.state, "pending", "disabledMcpServers does not reach .mcp.json");
    let st = |n: &str| snap.items.iter().find(|i| i.name == n && i.origin == "project").unwrap().state.clone();
    assert_eq!((st("pa").as_str(), st("pb").as_str(), st("pc").as_str()), ("active", "disabled", "pending"));
    let shared_user = snap.items.iter().find(|i| i.name == "shared" && i.origin == "user").unwrap();
    assert_eq!(shared_user.state, "active");
    assert_eq!(shared_user.root_states.get(&r1).map(String::as_str), Some("overridden"));
    assert!(!shared_user.root_states.contains_key(&r2));
    let ps_user = snap.items.iter().find(|i| i.name == "ps" && i.origin == "user").unwrap();
    assert_ne!(ps_user.state, "overridden");
    assert_ne!(ps.state, "overridden");
    let pk = find(&snap, "claude", "mcp", "pk");
    assert_eq!(pk.root, parent);
    assert!(snap.items.iter().all(|i| i.root != child), "a parent's projects key attaches nothing to a pushed child root");
    assert!(snap.items.iter().all(|i| i.name != "pk" || i.root == parent));
    assert!(snap.items.iter().filter(|i| i.origin == "project" || i.origin == "local").all(|i| i.root != child));
    // enableAllProjectMcpServers approves every project-file server.
    fx.h(".claude/settings.json", &s(json!({"enableAllProjectMcpServers": true})));
    let snap2 = fx.scan(&[r1.clone()]);
    assert_eq!(snap2.items.iter().find(|i| i.name == "pc" && i.origin == "project").unwrap().state, "active");
    // A root that is not pushed leaves the user server without a rootStates entry.
    fx.h(".claude/settings.json", "{}");
    let snap3 = fx.scan(&[r2.clone()]);
    assert!(snap3.items.iter().find(|i| i.name == "u1" && i.origin == "user").unwrap().root_states.is_empty());
    assert!(snap3.items.iter().any(|i| i.name == "loc" && i.root == r1), "local servers of unpushed projects are still listed");
}
