//! resources-inventory AC19 and AC40: the legacy `resources.list` (URL reduction, bounded Codex
//! call) against real muyad processes, each with its own HOME, PATH and SHELL.

#[path = "common/inv_proc.rs"]
mod inv_proc;
use inv_proc::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const SENT: [&str; 7] = ["SENT-USERINFO", "SENT-PATH", "SENT-QUERY", "SENT-ARG", "SENT-ENV", "SENT-CX", "SENT-OC"];

const CODEX_ANSWERS: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "codex-cli 0.144.4";;
  mcp) echo '[{"name":"cxurl","enabled":true,"transport":{"type":"streamable_http","url":"https://user:SENT-CX@host.test:9443/SENT-PATH?t=SENT-QUERY"}},{"name":"cxcmd","enabled":true,"transport":{"type":"stdio","command":"K=SENT-ENV npx -y SENT-ARG"}}]';;
  *) exit 0;;
esac
"#;

/// Everything of the test's tools lives under the stack's folder: the shim folder is first on PATH
/// and the shell is a script, so the host's tools and start-up files are never reached.
fn env_for(st: &Stack, shell: &str) -> Vec<(&'static str, String)> {
    vec![
        ("PATH", format!("{}:/usr/bin:/bin", st.dir.join("bin").display())),
        ("SHELL", shell.to_string()),
        empty_tool_candidates(),
    ]
}

fn names(r: &Value, key: &str, agent: &str) -> Vec<String> {
    r[key].as_array().unwrap().iter().filter(|m| m["agent"] == agent).map(|m| m["name"].as_str().unwrap().to_string()).collect()
}

fn mcp<'a>(r: &'a Value, name: &str) -> &'a Value {
    r["mcps"].as_array().unwrap().iter().find(|m| m["name"] == name).unwrap_or_else(|| panic!("no row {name}: {r}"))
}

#[test]
fn inventory_list_url_reduced() {
    let mut st = Stack::new("url");
    script(&st.dir.join("shell"), "#!/bin/sh\nexit 0\n");
    script(&st.dir.join("bin/codex"), CODEX_ANSWERS);
    json_file(
        &st.home.join(".claude/.mcp.json"),
        json!({"mcpServers": {
            "urlsrv": {"url": "https://user:SENT-USERINFO@example.test/SENT-PATH?k=SENT-QUERY#frag"},
            "portsrv": {"url": "http://example.test:8443/a/b"},
            "badurl": {"url": "not a url SENT-USERINFO"},
            "argsrv": {"command": "/bin/x --token SENT-ARG"},
            "envsrv": {"command": "K=SENT-ENV npx -y pkg"},
            "ysrv": {"command": "y"}
        }}),
    );
    json_file(
        &st.home.join(".config/opencode/opencode.json"),
        json!({"mcp": {
            "ocarr": {"type": "local", "command": ["/bin/oc --token SENT-OC", "SENT-ARG"]},
            "ocy": {"type": "local", "command": ["y"]},
            "ocurl": {"type": "remote", "url": "https://u:SENT-USERINFO@oc.test/SENT-PATH"}
        }}),
    );
    let sh = st.dir.join("shell").display().to_string();
    let env = env_for(&st, &sh);
    st.launch(&env, None);
    let mut app = App::connect(&st.sock());
    let r = app.rpc("resources.list", json!({})).unwrap();
    let text = r.to_string();
    for s in SENT {
        assert!(!text.contains(s), "{s} leaked: {text}");
    }
    assert_eq!(mcp(&r, "urlsrv")["command"], "https://example.test");
    assert_eq!(mcp(&r, "portsrv")["command"], "http://example.test:8443");
    assert_eq!(mcp(&r, "badurl")["command"], "");
    assert_eq!(mcp(&r, "argsrv")["command"], "/bin/x");
    assert_eq!(mcp(&r, "envsrv")["command"], "npx");
    assert_eq!(mcp(&r, "ysrv")["command"], "y");
    assert_eq!(mcp(&r, "ocarr")["command"], "/bin/oc");
    assert_eq!(mcp(&r, "ocy")["command"], "y");
    assert_eq!(mcp(&r, "ocurl")["command"], "https://oc.test");
    // The Codex rows came from the shim (healthy call: same rows as before, values reduced).
    assert_eq!(mcp(&r, "cxurl")["command"], "https://host.test:9443");
    assert_eq!(mcp(&r, "cxurl")["agent"], "codex");
    assert_eq!(mcp(&r, "cxcmd")["command"], "npx");
    assert_eq!(names(&r, "mcps", "codex").len(), 2);
}

const HANG: &str = "#!/bin/sh\necho $$ >> \"$HOME/shim.pids\"\nsleep 600 &\necho $! >> \"$HOME/shim.pids\"\nwait\n";
const HANG_SHELL: &str = "#!/bin/sh\necho $$ >> \"$HOME/shell.pids\"\nsleep 600 &\necho $! >> \"$HOME/shell.pids\"\nwait\n";
const VERSION_THEN_HANG: &str = "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"codex-cli 0.144.4\"; exit 0; fi\necho $$ >> \"$HOME/shim.pids\"\nsleep 600 &\necho $! >> \"$HOME/shim.pids\"\nwait\n";

fn claude_row(st: &Stack) {
    json_file(&st.home.join(".claude/.mcp.json"), json!({"mcpServers": {"listed": {"command": "y"}}}));
}

fn gone_within_1s(st: &Stack, after: Instant) {
    let all: Vec<i32> = pids_in(&st.home.join("shim.pids")).into_iter().chain(pids_in(&st.home.join("shell.pids"))).collect();
    assert!(!all.is_empty(), "the shim never ran");
    let end = after + Duration::from_secs(1);
    while all.iter().any(|p| alive(*p)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let left: Vec<_> = all.iter().filter(|p| alive(**p)).collect();
    assert!(left.is_empty(), "still alive 1 s after the reply: {left:?}");
}

#[test]
fn inventory_legacy_list_bounded() {
    // (a) the shim and the shell never exit on any argument.
    {
        let mut st = Stack::new("lega");
        claude_row(&st);
        script(&st.dir.join("bin/codex"), HANG);
        script(&st.dir.join("shell"), HANG_SHELL);
        let sh = st.dir.join("shell").display().to_string();
        let env = env_for(&st, &sh);
        st.launch(&env, None);
        let mut app = App::connect(&st.sock());
        for round in 1..=2 {
            let t = Instant::now();
            let r = app.rpc("resources.list", json!({})).unwrap();
            let took = t.elapsed();
            assert!(took < Duration::from_secs(6), "round {round}: {took:?}");
            assert_eq!(names(&r, "mcps", "claude"), vec!["listed"], "round {round}");
            assert_eq!(names(&r, "mcps", "codex").len(), 0, "round {round}");
            gone_within_1s(&st, Instant::now());
        }
        // A timeout is not remembered: the replaced shim is used by the next call, no restart.
        script(&st.dir.join("bin/codex"), CODEX_ANSWERS);
        let r = app.rpc("resources.list", json!({})).unwrap();
        assert!(names(&r, "mcps", "codex").contains(&"cxurl".to_string()), "{r}");
    }
    // (b) `--version` answers at once, `mcp list --json` never exits.
    {
        let mut st = Stack::new("legb");
        claude_row(&st);
        script(&st.dir.join("bin/codex"), VERSION_THEN_HANG);
        script(&st.dir.join("shell"), "#!/bin/sh\nexit 0\n");
        let sh = st.dir.join("shell").display().to_string();
        let env = env_for(&st, &sh);
        st.launch(&env, None);
        let mut app = App::connect(&st.sock());
        let t = Instant::now();
        let r = app.rpc("resources.list", json!({})).unwrap();
        assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
        assert_eq!(names(&r, "mcps", "claude"), vec!["listed"]);
        assert_eq!(names(&r, "mcps", "codex").len(), 0);
        gone_within_1s(&st, Instant::now());
    }
    // (c) a shim that answers both.
    {
        let mut st = Stack::new("legc");
        claude_row(&st);
        script(&st.dir.join("bin/codex"), CODEX_ANSWERS);
        script(&st.dir.join("shell"), "#!/bin/sh\nexit 0\n");
        let sh = st.dir.join("shell").display().to_string();
        let env = env_for(&st, &sh);
        st.launch(&env, None);
        let mut app = App::connect(&st.sock());
        let r = app.rpc("resources.list", json!({})).unwrap();
        assert_eq!(names(&r, "mcps", "codex"), vec!["cxurl", "cxcmd"]);
    }
}
