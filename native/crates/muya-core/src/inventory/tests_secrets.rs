use super::scanner::Scanner;
use super::testkit::*;
use super::tools::CliResult;
use serde_json::json;
use std::sync::Arc;

#[test]
fn inventory_no_secrets() {
    let fx = Fx::new();
    fx.shim("codex", 0);
    let sentinels: Vec<String> = (0..40).map(|i| format!("SENTINEL{i:02}ZZ")).collect();
    let s = |i: usize| sentinels[i].clone();
    let root = fx.root("r");
    fx.w("r/a.sh", "x");
    fx.w("r/a.py", "x");
    fx.h(".claude.json", &json!({"mcpServers": {
        "url": {"type": "http", "url": format!("https://user:{}@h.example:8443/{}?token={}#{}", s(0), s(1), s(2), s(3)),
                "headers": {"Authorization": s(4)}, "headersHelper": s(5), "oauth": {"clientSecret": s(6)}},
        "stdio": {"command": "/bin/node", "args": ["--key", s(7)], "env": {"API_KEY": s(8)}},
        "oneline": {"command": format!("/bin/x --token {}", s(9))},
        "envline": {"command": format!("K={} npx -y pkg", s(10))}
    }}).to_string());
    fx.h(".claude/settings.json", &json!({
        "env": {"TOKEN": s(11)}, "pluginConfigs": {"p": {"secret": s(12)}},
        "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
            {"type": "command", "command": format!("bash a.sh --secret {}", s(13))},
            {"type": "http", "url": format!("https://h.example/p?k={}", s(14)), "headers": {"X-Key": s(15)}},
            {"type": "prompt", "prompt": format!("remember {}", s(16))},
            {"type": "command", "command": format!("NAME={} ./a.sh", s(17))},
            {"type": "command", "command": format!("bash -c \"{}\"", s(18))},
            {"type": "command", "command": format!("bash -o {} a.sh", s(19))},
            {"type": "command", "command": format!("uv run --with {} a.py", s(20))}
        ]}]}
    }).to_string());
    fx.w("r/.claude/settings.json", &json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": format!("NAME={} ./a.sh", s(17))},
        {"type": "command", "command": format!("bash -c \"{}\"", s(18))},
        {"type": "command", "command": format!("bash -o {} a.sh", s(19))},
        {"type": "command", "command": format!("uv run --with {} a.py", s(20))}
    ]}]}}).to_string());
    fx.h(".claude/agents/inline.md", &format!("---\nname: inline\ndescription: ok\nmcpServers:\n  s:\n    command: {}\n    env:\n      K: {}\n---\nbody {}", s(21), s(22), s(23)));
    fx.h(".config/opencode/opencode.json", &json!({"mcp": {"oc": {"command": ["/bin/y", s(24)], "environment": {"K": s(25)}, "headers": {"A": s(26)}}}}).to_string());
    fx.w("r/.mcp.json", &format!("{{\"mcpServers\": {{\"broken\": {{\"command\": \"{}\"", s(27)));
    fx.h(".claude/plugins/synced/bk/manifest.json", &json!({"plugins": [{"name": "sp"}], "token": s(28)}).to_string());
    fx.h(".claude/plugins/synced/bk/sp.meta.json", &json!({"secret": s(29)}).to_string());
    fx.h(".claude/plugins/synced/bk/sp/.claude-plugin/plugin.json", &json!({"name": "sp", "commands": {"c": {"content": s(30), "description": "d"}}}).to_string());
    fx.h(".claude/skills/synced/sk/manifest.json", &json!({"skills": [{"name": "k"}], "token": s(31)}).to_string());
    fx.h(".claude/skills/synced/sk/k.meta.json", &json!({"secret": s(32)}).to_string());
    fx.h(".claude/skills/synced/sk/k/SKILL.md", "x");
    fx.h(".codex/config.toml", &format!("[mcp_servers.cx]\ncommand = \"x\"\n[mcp_servers.cx.env]\nK = \"{}\"\n", s(33)));
    let cli = format!("[{{\"name\":\"cx\",\"enabled\":true,\"transport\":{{\"type\":\"streamable_http\",\"url\":\"https://c.example/p?k={}\",\"http_headers\":{{\"A\":\"{}\"}},\"env_http_headers\":{{\"B\":\"{}\"}},\"bearer_token_env_var\":\"{}\"}}}}]", s(34), s(35), s(36), s(37));
    let runner = Canned::new(move |_, args, _| if args[0] == "plugin" { CliResult::Ok(b"{\"installed\":[]}".to_vec()) } else { CliResult::Ok(cli.clone().into_bytes()) });
    let mut sc = Scanner::new(fx.config(), Arc::new(runner.clone()));
    sc.refresh(Some(&[root.clone()]));
    let wire = serde_json::to_string(sc.snapshot().unwrap()).unwrap();
    let cache = sc.to_cache();
    for (i, sentinel) in sentinels.iter().enumerate() {
        assert!(!wire.contains(sentinel), "sentinel {i} reached the snapshot");
        assert!(!cache.contains(sentinel), "sentinel {i} reached the cache");
    }
    let snap = sc.snapshot().unwrap();
    assert!(snap.warnings.iter().any(|w| w.code == "parse-error"));
    assert!(snap.warnings.iter().all(|w| w.path.len() < 400 && w.code.chars().all(|c| c.is_ascii_lowercase() || c == '-')));
    // The reduced values are still there.
    assert_eq!(find(snap, "claude", "mcp", "url").url_host, "https://h.example:8443");
    assert_eq!(find(snap, "claude", "mcp", "oneline").command, "x");
    assert_eq!(find(snap, "claude", "mcp", "envline").command, "npx");
    assert_eq!(find(snap, "opencode", "mcp", "oc").command, "y");
    assert!(find(snap, "claude", "agent", "inline").diagnostics.contains(&"inline-mcp-servers".to_string()));
}
