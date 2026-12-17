//! Past sessions of all three agents in one list, from a synthetic HOME and fake `codex` / `opencode` binaries first on
//! PATH. Own test binary: both CLIs' lookups are cached for the whole process, so PATH and HOME are chosen before anything asks.
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

fn script(dir: &std::path::Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn claude_codex_and_opencode_past_sessions_come_back_in_one_list() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Claude: one transcript with a cwd and a branch, one without any cwd.
    let proj = home.join(".claude/projects/-w-claude");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("c-1.jsonl"),
        "{\"type\":\"user\",\"cwd\":\"/w/claude\",\"gitBranch\":\"main\",\"timestamp\":\"2026-12-01T10:00:00Z\"}\n",
    )
    .unwrap();
    std::fs::write(proj.join("c-2.jsonl"), "{\"type\":\"summary\"}\n").unwrap();
    // Codex: `app-server --help` answers; the app-server run answers request id 2 with one thread.
    script(
        &bin,
        "codex",
        r#"if [ "$2" = "--help" ]; then exit 0; fi
while read -r line; do
  case "$line" in
    *'"id":2'*) echo '{"id":2,"result":{"data":[{"id":"0199aaaa-bbbb-cccc-dddd-eeeeffff0000","name":"fix parser","cwd":"/w/codex","createdAt":1790000000,"gitInfo":{"branch":"dev"},"status":{"type":"idle"}}]}}'; exit 0;;
  esac
done"#,
    );
    // opencode: the capability probe prints help; `session list` prints JSON.
    script(
        &bin,
        "opencode",
        r#"case "$*" in
  *"session list"*) echo '[{"id":"ses_1","title":"refactor auth","updated":1790000001000,"created":1790000000500,"directory":"/w/oc"}]';;
  *) echo "Usage: opencode";;
esac"#,
    );
    let old = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{old}", bin.display()));
    std::env::set_var("HOME", &home);

    let agents = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let all = agents(&["claude", "codex", "opencode"]);
    // The CLI listings refresh in the background (the first caller waits ~1 s at most): poll until both arrived.
    let deadline = Instant::now() + Duration::from_secs(15);
    let rows = loop {
        let rows = muya_core::history::list_session_history_for(&all).unwrap();
        if rows.iter().any(|r| r.agent == "codex") && rows.iter().any(|r| r.agent == "opencode") {
            break rows;
        }
        assert!(
            Instant::now() < deadline,
            "no codex/opencode rows: {:?}",
            rows.iter().map(|r| &r.agent).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    let kinds: Vec<_> = rows.iter().map(|r| r.agent.as_str()).collect();
    assert_eq!(
        kinds.iter().filter(|k| **k == "claude").count(),
        2,
        "{kinds:?}"
    );
    let codex = rows.iter().find(|r| r.agent == "codex").unwrap();
    assert_eq!(codex.session_id, "0199aaaa-bbbb-cccc-dddd-eeeeffff0000");
    assert_eq!(
        (
            codex.name.as_deref(),
            codex.cwd.as_str(),
            codex.git_branch.as_deref()
        ),
        (Some("fix parser"), "/w/codex", Some("dev"))
    );
    assert_eq!(
        codex.resume_command.as_deref(),
        Some("codex resume 0199aaaa-bbbb-cccc-dddd-eeeeffff0000")
    );
    let oc = rows.iter().find(|r| r.agent == "opencode").unwrap();
    assert_eq!(
        (oc.name.as_deref(), oc.cwd.as_str()),
        (Some("refactor auth"), "/w/oc")
    );
    assert!(oc
        .resume_command
        .as_deref()
        .unwrap()
        .contains("--session ses_1"));
    let claude: Vec<_> = rows.iter().filter(|r| r.agent == "claude").collect();
    let known = claude.iter().find(|r| r.session_id == "c-1").unwrap();
    assert_eq!(
        (
            known.cwd.as_str(),
            known.cwd_known,
            known.git_branch.as_deref()
        ),
        ("/w/claude", true, Some("main"))
    );
    let unknown = claude.iter().find(|r| r.session_id == "c-2").unwrap();
    assert_eq!((unknown.cwd.as_str(), unknown.cwd_known), ("", false));
    // Newest first across agents.
    assert!(rows
        .windows(2)
        .all(|w| w[0].last_modified >= w[1].last_modified));

    // The agent filter: only what was asked for; the default list stays Claude-only.
    let only = |a: &[&str]| muya_core::history::list_session_history_for(&agents(a)).unwrap();
    assert!(only(&["codex"]).iter().all(|r| r.agent == "codex"));
    assert!(only(&["opencode"]).iter().all(|r| r.agent == "opencode"));
    assert!(only(&["claude"]).iter().all(|r| r.agent == "claude"));
    assert!(only(&["nonsense"]).is_empty());
    assert!(muya_core::history::list_session_history()
        .unwrap()
        .iter()
        .all(|r| r.agent == "claude"));
}
