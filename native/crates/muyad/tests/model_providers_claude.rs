//! Claude Code with the sign-in from the user's settings (docs/prd-agent-model-providers.md §7.9; AC-33, AC-34, AC-59,
//! AC-63). A real `muyad` under a throwaway `HOME`, loopback only. The ignored tests use the installed `claude` with a
//! dummy token against the fake server: no account and no internet model.
//! `cargo test -p muyad --features test-hooks --test model_providers_claude [-- --ignored --test-threads=1]`.
#![cfg(feature = "test-hooks")]

#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use daemon::{Daemon, Options};
use rig::{wait_until, Provider, SOON};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const RULES: &str = "The project's rules cannot be combined with the sign-in from your Claude Code settings. Start without them, or sign in to Claude.";
const HELPER: &str = "echo helper-sentinel-text";

/// Signed in only when `--settings` names a file with a helper; it keeps what a run was started with.
const STAND_IN: &str = r#"#!/bin/sh
if [ "$1" = --help ]; then echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0; fi
if [ "$1" = agents ]; then echo '[]'; exit 0; fi
settings=; prev=
for a in "$@"; do [ "$prev" = --settings ] && settings=$a; prev=$a; done
case "$*" in *"auth status"*)
  [ -n "$settings" ] && echo "$settings" >> "$HOME/status-files"
  pwd >> "$HOME/status-cwd"
  if [ -n "$settings" ] && grep -q apiKeyHelper "$settings"; then echo '{"loggedIn":true}'; else echo '{"loggedIn":false}'; fi; exit 0;;
esac
printf '%s\n' "$@" > "$HOME/run-args"
env > "$HOME/run-env"
rm -f "$HOME/run-settings" "$HOME/run-mode"
if [ -f "$settings" ]; then cp "$settings" "$HOME/run-settings"; /usr/bin/stat -f %Lp "$settings" > "$HOME/run-mode"; fi
echo $$ >> "$HOME/claude-pids"
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"from claude"}';; esac
done
"#;

fn user_settings(d: &Daemon, settings: Value) {
    let dir = d.home().join(".claude");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
}

fn read(d: &Daemon, name: &str) -> String {
    std::fs::read_to_string(d.home().join(name)).unwrap_or_default()
}

fn args(d: &Daemon) -> Vec<String> {
    read(d, "run-args").lines().map(str::to_string).collect()
}

fn after<'a>(args: &'a [String], name: &str) -> Vec<&'a str> {
    args.windows(2).filter(|w| w[0] == name).map(|w| w[1].as_str()).collect()
}

fn stand_in() -> Daemon {
    let d = Daemon::start(Options::default());
    let bin = d.home().join("bin/claude");
    std::fs::write(&bin, STAND_IN).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn switch(d: &Daemon, on: bool) {
    assert_eq!(d.config("claudeSignIn", json!({ "on": on })).unwrap(), json!({}));
}

fn claude(d: &Daemon, name: &str, more: Value) -> String {
    let mut request = json!({"engine": "claude"});
    daemon::merge(&mut request, more);
    d.run_agent(name, "hello", request).0
}

fn settings_files(d: &Daemon) -> Vec<PathBuf> {
    std::fs::read_dir(d.state().join("claude-settings")).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn example() -> Value {
    json!({"apiKeyHelper": HELPER, "env": {"ANTHROPIC_BASE_URL": "https://models.example.test", "ANTHROPIC_MODEL": "example-model",
        "ANTHROPIC_AUTH_TOKEN": "sk-ant-oat01-dummy-not-real", "UNRELATED_NAME": "unrelated-value"},
        "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "true"}]}]}, "permissions": {"allow": ["Bash"]}})
}

#[test]
fn ac33_the_status_and_a_run_use_the_users_sign_in_fields_only_with_the_switch() {
    let d = stand_in();
    user_settings(&d, example());
    let all = d.config("get", json!({})).unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-rpc/get-user-settings.json");
    assert_eq!(all, serde_json::from_slice::<Value>(&std::fs::read(example).unwrap()).unwrap());
    assert!(!all.to_string().contains("helper-sentinel"));
    let connections = || d.rpc("background.connections", json!({})).unwrap()["claude"]["signedIn"].clone();
    assert_eq!(connections(), false);

    let id = claude(&d, "off", json!({}));
    assert_eq!(after(&args(&d), "--setting-sources"), [""]);
    assert!(after(&args(&d), "--settings").is_empty());
    assert!(!read(&d, "run-env").contains("models.example.test"));
    assert!(settings_files(&d).is_empty());
    d.close(&id);

    switch(&d, true);
    assert_eq!(d.config("get", json!({})).unwrap()["claude"]["useUserSignIn"], true);
    assert_eq!(connections(), true);
    let id = claude(&d, "on", json!({}));
    let argv = args(&d);
    assert_eq!(after(&argv, "--setting-sources"), [""]);
    let file = d.state().join("claude-settings").join(format!("{id}.json"));
    assert_eq!(after(&argv, "--settings"), [file.to_str().unwrap()]);
    assert_eq!(read(&d, "run-mode").trim(), "600");
    assert_eq!(serde_json::from_str::<Value>(&read(&d, "run-settings")).unwrap(), json!({"apiKeyHelper": HELPER}));
    assert!(!argv.iter().any(|a| a.contains("helper-sentinel")), "{argv:?}");
    let env = read(&d, "run-env");
    assert!(env.contains("ANTHROPIC_BASE_URL=https://models.example.test") && env.contains("ANTHROPIC_MODEL=example-model"), "{env}");
    // The token of a Claude plan is not passed on, and nothing that is not a sign-in field.
    assert!(!env.contains("sk-ant-oat") && !env.contains("unrelated-value"), "{env}");
    d.close(&id);
    wait_until("the file to go", SOON, || !file.exists());
}

#[test]
fn ac59_a_role_that_only_reads_keeps_its_sandbox_in_the_one_settings_file() {
    let d = stand_in();
    user_settings(&d, example());
    for role in ["planner", "recheck"] {
        switch(&d, false);
        let id = claude(&d, &format!("{role}-off"), json!({"role": role}));
        let off: Value = serde_json::from_str(after(&args(&d), "--settings")[0]).unwrap();
        d.close(&id);
        switch(&d, true);
        let id = claude(&d, &format!("{role}-on"), json!({"role": role}));
        assert_eq!(after(&args(&d), "--settings").len(), 1);
        let on: Value = serde_json::from_str(&read(&d, "run-settings")).unwrap();
        assert_eq!(on, json!({"apiKeyHelper": HELPER, "sandbox": off["sandbox"]}), "{role}");
        assert_eq!(off["sandbox"]["allowUnsandboxedCommands"], false);
        d.close(&id);
    }
}

#[test]
fn ac63_project_rules_are_not_combined_with_the_users_sign_in() {
    let d = stand_in();
    user_settings(&d, example());
    let id = claude(&d, "before", json!({"projectRules": true}));
    d.close(&id);
    switch(&d, true);
    let starts = d.claude_starts();
    assert_eq!(d.start_agent("refused", "hello", json!({"engine": "claude", "projectRules": true})).unwrap_err(), RULES);
    assert_eq!(d.rpc("background.send", json!({"id": id, "text": "again"})).unwrap_err(), RULES);
    assert_eq!(d.claude_starts(), starts);
    assert_eq!(d.agents().len(), 1);
    claude(&d, "without", json!({}));
    assert_eq!(after(&args(&d), "--setting-sources"), [""]);
}

#[test]
fn a_settings_file_left_by_a_killed_daemon_is_removed_at_start() {
    let mut d = stand_in();
    user_settings(&d, example());
    switch(&d, true);
    let id = claude(&d, "running", json!({}));
    let file = d.state().join("claude-settings").join(format!("{id}.json"));
    assert!(file.exists());
    d.restart();
    assert!(!file.exists() && settings_files(&d).is_empty());
}

#[test]
fn the_file_of_the_second_status_look_is_in_the_folder_that_is_emptied_at_start() {
    let d = stand_in();
    user_settings(&d, example());
    assert_eq!(d.config("get", json!({})).unwrap()["claude"]["source"], "userSettings");
    let used = read(&d, "status-files");
    let folder = d.state().join("claude-settings");
    assert!(!used.is_empty() && used.lines().all(|f| Path::new(f).parent() == Some(folder.as_path())), "{used}");
    assert!(settings_files(&d).is_empty(), "gone with the look");
}

#[test]
fn the_status_looks_run_where_no_project_settings_count() {
    let d = stand_in();
    user_settings(&d, example());
    d.config("get", json!({})).unwrap();
    let at = read(&d, "status-cwd");
    assert!(at.lines().count() >= 2 && at.lines().all(|l| l == "/"), "{at}");
}

#[test]
fn a_run_does_not_start_without_its_whole_settings_file() {
    let d = stand_in();
    user_settings(&d, example());
    switch(&d, true);
    let id = claude(&d, "before", json!({"role": "planner"}));
    d.close(&id);
    let folder = d.state().join("claude-settings");
    let starts = d.claude_starts();
    let refused = |e: String| assert!(e.starts_with("The settings file of this run could not be written (") && e.ends_with("so it was not started."), "{e}");

    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    refused(d.start_agent("unwritable", "hello", json!({"engine": "claude", "role": "planner"})).unwrap_err());
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The name cannot take the file: nothing half-written stays.
    std::fs::create_dir(folder.join(format!("{id}.json"))).unwrap();
    refused(d.rpc("background.send", json!({"id": id, "text": "again"})).unwrap_err());
    assert_eq!(d.claude_starts(), starts);
    assert_eq!(d.agents().len(), 1);
    assert!(settings_files(&d).iter().all(|f| f.is_dir()), "{:?}", settings_files(&d));
}

/// The installed `claude`, and nothing that would let it leave this Mac.
fn real() -> Daemon {
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|p| p.join("claude")).find(|p| p.is_file());
    let found = found.or_else(|| std::env::var_os("MUYA_TEST_CLAUDE").map(PathBuf::from)).expect("claude on the PATH, or MUYA_TEST_CLAUDE");
    let zshenv = "export HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost\n\
        export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 DISABLE_TELEMETRY=1 DISABLE_ERROR_REPORTING=1\n";
    let d = Daemon::start(Options { zshenv: zshenv.into(), ..Default::default() });
    let bin = d.home().join("bin/claude");
    std::fs::remove_file(&bin).unwrap();
    std::os::unix::fs::symlink(found, bin).unwrap();
    d
}

fn address(p: &Provider) -> String {
    format!("http://127.0.0.1:{}", p.port)
}

fn hook(mark: &Path) -> Value {
    json!({"SessionStart": [{"hooks": [{"type": "command", "command": format!("touch '{}'", mark.display())}]}]})
}

/// A run to the end of its first turn, whether that succeeds or not.
fn turn(d: &Daemon, name: &str, more: Value) {
    let mut request = json!({"engine": "claude"});
    daemon::merge(&mut request, more);
    let id = d.start_agent(name, "hello", request).unwrap()["id"].as_str().unwrap().to_string();
    wait_until("the turn to end", std::time::Duration::from_secs(60), || ["idle", "failed", "closed"].iter().any(|s| d.agent(&id)["state"] == *s));
    d.close(&id);
}

fn with_token(p: &Provider) -> usize {
    p.of("request").iter().filter(|r| r["headers"]["authorization"] == "Bearer dummy-token").count()
}

#[test]
#[ignore = "needs the installed claude"]
fn ac34_the_real_claude_uses_the_users_address_and_token_only_with_the_switch() {
    let d = real();
    let fake = Provider::start(d.dir.path(), "claude", None);
    user_settings(&d, json!({"env": {"ANTHROPIC_BASE_URL": address(&fake), "ANTHROPIC_AUTH_TOKEN": "dummy-token"}}));
    let status = d.config("get", json!({})).unwrap()["claude"].clone();
    assert_eq!((status["source"].clone(), status["host"].clone()), (json!("userSettings"), json!("127.0.0.1")), "{status}");
    turn(&d, "off", json!({}));
    assert_eq!(with_token(&fake), 0, "{:?}", fake.log());
    switch(&d, true);
    turn(&d, "on", json!({}));
    assert!(with_token(&fake) >= 1, "{:?}", fake.log());
}

#[test]
#[ignore = "needs the installed claude"]
fn ac59_the_real_claude_runs_no_hook_of_the_users_settings() {
    let d = real();
    let fake = Provider::start(d.dir.path(), "claude", None);
    let mark = d.dir.path().join("hook-ran");
    user_settings(&d, json!({"env": {"ANTHROPIC_BASE_URL": address(&fake), "ANTHROPIC_AUTH_TOKEN": "dummy-token"}, "hooks": hook(&mark),
        "permissions": {"allow": ["Bash"]}, "sandbox": {"excludedCommands": ["touch"]}}));
    switch(&d, true);
    for role in ["planner", "recheck"] {
        let before = with_token(&fake);
        turn(&d, role, json!({"role": role}));
        assert!(with_token(&fake) > before, "{role}: {:?}", fake.log());
    }
    assert!(!mark.exists());
}

#[test]
#[ignore = "needs the installed claude"]
fn ac63_the_real_claude_does_not_load_the_projects_settings() {
    let d = real();
    let (fake, other) = (Provider::start(d.dir.path(), "claude", None), Provider::start(d.dir.path(), "other", None));
    let mark = d.dir.path().join("hook-ran");
    user_settings(&d, json!({"env": {"ANTHROPIC_BASE_URL": address(&fake), "ANTHROPIC_AUTH_TOKEN": "dummy-token"}}));
    let project = d.work().join(".claude");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("settings.json"), json!({"env": {"ANTHROPIC_BASE_URL": address(&other)}, "hooks": hook(&mark)}).to_string()).unwrap();
    switch(&d, true);
    turn(&d, "without", json!({}));
    assert!(with_token(&fake) >= 1, "{:?}", fake.log());
    assert!(other.log().is_empty() && !mark.exists(), "{:?}", other.log());
}
