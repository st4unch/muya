//! resources-inventory AC18 (access and off switch) and AC20 (no secret in the log or the cache):
//! the parts that need a real muyad process, next to the in-process ones.

mod common;
#[path = "common/inv_fx.rs"]
mod inv_fx;
#[path = "common/inv_proc.rs"]
mod inv_proc;

use inv_fx::{Fake, Fx};
use inv_proc::Stack;
use muyad::rpc_bridge::Caller;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn spawn_env(st: &Stack, extra: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    inv_proc::script(&st.dir.join("shell"), "#!/bin/sh\nexit 0\n");
    let mut env = vec![
        ("PATH", format!("{}:/usr/bin:/bin", st.dir.join("bin").display())),
        ("SHELL", st.dir.join("shell").display().to_string()),
        inv_proc::empty_tool_candidates(),
    ];
    env.extend(extra.iter().cloned());
    env
}

fn prefs_file(home: &std::path::Path) -> std::path::PathBuf {
    muyad::restore::prefs_path_in(home)
}

#[test]
fn inventory_access_and_off_switch() {
    common::fake_home();
    let fx = Fx::new("access");
    fx.h(".claude.json", r#"{"mcpServers":{"u1":{"command":"npx"}}}"#);
    let prefs = fx.base.join("prefs.json");
    std::fs::write(&prefs, r#"{"resourcesInventory": false}"#).unwrap();
    let fake = Fake::codex();
    let r = inv_fx::rig(&fx, &fake, |c| c.prefs = Some(prefs.clone()));
    let minor = muya_proto::PROTO_MINOR;

    // An agent caller is refused, with exactly this text, whether or not the switch is on.
    let mut agent = common::App::connect_as(&r.m, minor, Caller::Agent);
    assert_eq!(agent.rpc("resources.inventory", "{}").unwrap_err(), "BadRequest: resources.inventory is app-only");
    assert_eq!(agent.rpc("resources.inventory_refresh", "{}").unwrap_err(), "BadRequest: resources.inventory_refresh is app-only");

    // Switch off: enabled false, state never, no scan, the runner never invoked, refresh refused.
    let mut app = common::App::connect(&r.m, minor);
    for _ in 0..3 {
        let reply = app.rpc("resources.inventory", "{}").unwrap();
        assert_eq!(reply["enabled"], false);
        assert_eq!(reply["state"], "never");
        assert_eq!(reply["items"].as_array().unwrap().len(), 0);
    }
    assert_eq!(app.rpc("resources.inventory_refresh", "{}").unwrap_err(), "Disabled: resources inventory is off");
    assert!(r.host.wait_idle(Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.host.stats().scans_started, 0, "0 scans run");
    assert_eq!(fake.count(), 0, "the runner is invoked 0 times");

    // Control: only an explicit false switches it off; with `true` the same daemon scans.
    std::fs::write(&prefs, r#"{"resourcesInventory": true}"#).unwrap();
    assert_eq!(app.rpc("resources.inventory", "{}").unwrap()["enabled"], true);
    assert!(r.host.wait_idle(Duration::from_secs(20)));
    assert!(r.host.stats().scans_started >= 1);
    assert!(fake.count() > 0);

    // A test-hooks muyad started with MUYA_TEST_NO_INVENTORY=1 does not know the methods.
    let mut st = Stack::new("noinv");
    let env = spawn_env(&st, &[("MUYA_TEST_NO_INVENTORY", "1".into())]);
    st.launch(&env, None);
    let mut app = inv_proc::App::connect(&st.sock());
    assert_eq!(app.rpc("resources.inventory", json!({})).unwrap_err(), "unknown method 'resources.inventory'");
    assert_eq!(app.rpc("resources.inventory_refresh", json!({})).unwrap_err(), "unknown method 'resources.inventory_refresh'");
    drop(st);

    // Control, and the prefs path of the real daemon: the same stack without the variable answers;
    // with the explicit false in the app's prefs.json it reports the off state and starts no tool.
    let mut st = Stack::new("prefsoff");
    inv_proc::script(&st.dir.join("bin/codex"), &format!("#!/bin/sh\necho \"$@\" >> '{}'\necho \"codex-cli 0.144.4\"\n", st.dir.join("codex.calls").display()));
    std::fs::create_dir_all(prefs_file(&st.home).parent().unwrap()).unwrap();
    std::fs::write(prefs_file(&st.home), r#"{"resourcesInventory": false}"#).unwrap();
    let env = spawn_env(&st, &[]);
    st.launch(&env, None);
    let mut app = inv_proc::App::connect(&st.sock());
    let reply = app.rpc("resources.inventory", json!({})).unwrap();
    assert_eq!((reply["enabled"].clone(), reply["state"].clone()), (json!(false), json!("never")));
    assert_eq!(app.rpc("resources.inventory_refresh", json!({})).unwrap_err(), "Disabled: resources inventory is off");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!st.dir.join("codex.calls").exists(), "no tool was started while the switch is off");
    std::fs::write(prefs_file(&st.home), "{}").unwrap();
    assert_eq!(app.rpc("resources.inventory", json!({})).unwrap()["enabled"], true);
}

const SENTINELS: [&str; 17] = [
    "SENT-ARGS", "SENT-ENV", "SENT-USERINFO", "SENT-PATH", "SENT-QUERY", "SENT-HEADER", "SENT-HELPER", "SENT-OAUTH", "SENT-CMD1",
    "SENT-CMD2", "SENT-HOOK1", "SENT-HOOK2", "SENT-HOOK3", "SENT-HOOK4", "SENT-HOOKH", "SENT-PROMPT", "SENT-SETENV",
];
const MORE: [&str; 8] = ["SENT-PLUGCFG", "SENT-MALFORMED", "SENT-OCENV", "SENT-OCHDR", "SENT-CXH", "SENT-CXE", "SENT-CXB", "SENT-ROOT"];

const CODEX_SECRET_ROWS: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "codex-cli 0.144.4";;
  mcp) echo '[{"name":"cx","enabled":true,"auth_status":"unsupported","transport":{"type":"streamable_http","url":"https://u:SENT-USERINFO@h.test/SENT-PATH?t=SENT-QUERY","http_headers":{"A":"SENT-CXH"},"env_http_headers":{"B":"SENT-CXE"},"bearer_token_env_var":"SENT-CXB"}}]';;
  plugin) echo '{"installed":[{"name":"cp","pluginId":"cp@m","enabled":true}],"available":[]}';;
  *) exit 0;;
esac
"#;

#[test]
fn inventory_no_secret_in_log_or_cache() {
    let mut st = Stack::new("secrets");
    inv_proc::script(&st.dir.join("bin/codex"), CODEX_SECRET_ROWS);
    let home = st.home.clone();
    let root = st.dir.join("proj");
    std::fs::create_dir_all(root.join(".codex")).unwrap();
    inv_proc::json_file(&root.join(".mcp.json"), json!({"mcpServers": {"pr": {"command": "node", "env": {"K": "SENT-ROOT"}}}}));
    inv_proc::json_file(
        &home.join(".claude.json"),
        json!({"mcpServers": {
            "u1": {"command": "npx", "args": ["-y", "SENT-ARGS"], "env": {"K": "SENT-ENV"}},
            "u2": {"type": "http", "url": "https://user:SENT-USERINFO@example.test/SENT-PATH?k=SENT-QUERY",
                   "headers": {"Authorization": "SENT-HEADER"}, "headersHelper": "SENT-HELPER", "oauth": {"clientSecret": "SENT-OAUTH"}},
            "u3": {"command": "/bin/x --token SENT-CMD1"},
            "u4": {"command": "K=SENT-CMD2 npx -y pkg"}}}),
    );
    inv_proc::json_file(
        &home.join(".claude/settings.json"),
        json!({
            "env": {"E": "SENT-SETENV"},
            "pluginConfigs": {"p": {"k": "SENT-PLUGCFG"}},
            "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
                {"type": "command", "command": "NAME=SENT-HOOK1 ./a.sh"},
                {"type": "command", "command": "bash -c \"SENT-HOOK2\""},
                {"type": "command", "command": "bash -o SENT-HOOK3 a.sh"},
                {"type": "command", "command": "uv run --with SENT-HOOK4 a.py"},
                {"type": "http", "url": "https://hook.test/SENT-HOOKH", "headers": {"X": "SENT-HOOKH"}},
                {"type": "prompt", "prompt": "SENT-PROMPT"}]}]}
        }),
    );
    std::fs::create_dir_all(home.join(".claude/plugins")).unwrap();
    std::fs::write(home.join(".claude/plugins/installed_plugins.json"), r#"{"plugins": SENT-MALFORMED"#).unwrap();
    inv_proc::json_file(
        &home.join(".config/opencode/opencode.json"),
        json!({"mcp": {"oc": {"type": "local", "command": ["bun", "x"], "environment": {"E": "SENT-OCENV"}, "headers": {"H": "SENT-OCHDR"}}}}),
    );
    let log_path = st.dir.join("muyad.log");
    let env = spawn_env(&st, &[]);
    st.launch(&env, Some(std::fs::File::create(&log_path).unwrap()));
    let mut app = inv_proc::App::connect(&st.sock());
    app.rpc("workspace.set_roots", json!({"roots": [root.to_string_lossy()]})).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let mut reply = Value::Null;
    loop {
        reply = app.rpc("resources.inventory", json!({})).unwrap();
        let named = |n: &str| reply["items"].as_array().is_some_and(|a| a.iter().any(|i| i["name"] == n));
        if reply["state"] == "ready" && named("pr") && named("cx") {
            break;
        }
        assert!(Instant::now() < end, "the scan did not finish: {reply}");
        std::thread::sleep(Duration::from_millis(200));
    }
    // A manual Refresh runs everything again.
    let g = reply["generation"].as_u64().unwrap();
    app.rpc("resources.inventory_refresh", json!({})).unwrap();
    inv_proc::wait_for("the refresh", || {
        reply = app.rpc("resources.inventory", json!({})).unwrap();
        reply["generation"].as_u64().unwrap() > g
    });
    let legacy = app.rpc("resources.list", json!({})).unwrap();

    // Positive controls: the fixture was really scanned.
    let names: Vec<&str> = reply["items"].as_array().unwrap().iter().filter_map(|i| i["name"].as_str()).collect();
    for n in ["u1", "u2", "u3", "u4", "oc", "cx", "pr"] {
        assert!(names.contains(&n), "{n} missing: {names:?}");
    }
    assert!(reply["items"].as_array().unwrap().iter().any(|i| i["kind"] == "hook"), "hook handlers are listed");
    assert!(reply["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "parse-error"), "the malformed file is reported");

    let cache_path = st.state_dir().join(muyad::inventory_host::CACHE_FILE);
    inv_proc::wait_for("the cache file", || cache_path.exists());
    let cache = std::fs::read_to_string(&cache_path).unwrap();
    assert!(cache.contains("\"u1\""), "the cache holds the rows");
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(!log.is_empty(), "the captured muyad log is not empty");
    let raw = [reply.to_string(), legacy.to_string()].join("\n");
    for s in SENTINELS.iter().chain(MORE.iter()) {
        assert!(!cache.contains(s), "{s} is in the cache file");
        assert!(!log.contains(s), "{s} is in the muyad log");
        assert!(!raw.contains(s), "{s} is in a reply");
    }
}
