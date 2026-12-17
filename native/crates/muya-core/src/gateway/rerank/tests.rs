use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

// Keep timed subprocess fixtures off each other's startup path in the workspace suite.
pub(super) static PROCESS_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixture(dir: &Path, script: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let bin = dir.join("claude");
    std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    bin
}

fn setting() -> SearchModel {
    SearchModel::from_value(json!({"cli":"claude","model":"haiku","mode":"always"})).unwrap()
}

#[test]
fn model_lists_and_answers() {
    assert_eq!(cli::codex_models(br#"{"models":[{"slug":"visible","visibility":"list","extra":1},{"slug":"hidden","visibility":"hide"}]}"#), ["visible"]);
    assert_eq!(
        cli::opencode_models(
            b"note\nopencode/free\n\n openai/gpt \nignored/warning text\nopencode/free\n"
        ),
        ["opencode/free", "openai/gpt"]
    );
    assert_eq!(
        cli::answer(
            SearchCli::Codex,
            br#"{"type":"item.completed","item":{"type":"agent_message","text":"[\"some.id\"]"}}
{"type":"turn.completed","usage":{"input_tokens":3}}"#
        ),
        Some(vec!["some.id".into()])
    );
    assert_eq!(
        cli::answer(
            SearchCli::Opencode,
            br#"{"type":"text","part":{"text":"[\"some.id\"]"}}"#
        ),
        Some(vec!["some.id".into()])
    );
}

#[test]
fn prompt_only_has_projection_and_answer_only_has_known_unique_ids() {
    let entries = muya_tool_catalog::entries();
    let mut entry = entries[0].clone();
    entry.description = "é".repeat(250);
    let input = prompt("query", &[&entry]);
    let payload: Value = serde_json::from_str(input.lines().last().unwrap()).unwrap();
    assert_eq!(payload["query"], "query");
    assert_eq!(payload["candidates"][0].as_object().unwrap().len(), 3);
    assert_eq!(
        payload["candidates"][0]["description"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        200
    );
    assert_eq!(
        valid_ids(
            vec!["external.id".into(), entry.id.clone(), entry.id.clone()],
            &[&entry]
        ),
        vec![entry.id]
    );
}

#[tokio::test]
async fn cli_failures_are_bounded_and_process_group_is_stopped() {
    let _lock = PROCESS_TESTS.lock().await;
    let home = tempfile::tempdir().unwrap();
    let env = cli::Environment::fixture(home.path(), home.path());
    for (script, expected) in [
        ("exit 1", Failure::Failed),
        ("printf garbage", Failure::InvalidAnswer),
        (
            "printf '%s' '{\"result\":\"[\\\"not.a.candidate\\\"]\"}'",
            Failure::InvalidAnswer,
        ),
        ("/usr/bin/head -c 65537 /dev/zero", Failure::OutputLimit),
    ] {
        let bin = env.fixture_binary(fixture(home.path(), script));
        let started = Instant::now();
        let result = invoke(
            &env,
            &bin,
            &setting(),
            "query",
            &[&catalog().entries[0]],
            // Each fake answers at once; the deadline only bounds a stuck run. 3 s keeps a loaded machine (the full
            // workspace test run) from turning these answers into a timeout.
            started + Duration::from_secs(3),
        )
        .await;
        assert_eq!(result, Err(expected));
        println!("fake {expected:?} in {} ms", ms(started));
        assert!(started.elapsed() < Duration::from_millis(3300));
    }
    let bin = env.fixture_binary(fixture(
        home.path(),
        "printf '%s' \"$$\" > \"$HOME/pid\"; exec /bin/sleep 30",
    ));
    let started = Instant::now();
    assert_eq!(
        invoke(
            &env,
            &bin,
            &setting(),
            "query",
            &[&catalog().entries[0]],
            started + Duration::from_secs(1)
        )
        .await,
        Err(Failure::Timeout)
    );
    assert!(started.elapsed() < Duration::from_millis(1300));
    println!("fake timeout in {} ms", ms(started));
    let pid: i32 = std::fs::read_to_string(home.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    let started = Instant::now();
    assert_eq!(
        invoke(
            &env,
            &env.fixture_binary(home.path().join("missing")),
            &setting(),
            "query",
            &[&catalog().entries[0]],
            started + Duration::from_secs(1)
        )
        .await,
        Err(Failure::Missing)
    );
    assert!(started.elapsed() < Duration::from_millis(1300));
}

#[test]
fn cache_uses_query_catalogue_and_selection_and_pause_expires() {
    let now = Instant::now();
    let mut state = State::default();
    let choice = setting();
    let key = Key::new(&choice, "  TEST  query ", 1);
    state.select(&key);
    state.success(key.clone(), vec!["muya.usage".into()]);
    assert_eq!(
        state.get(&Key::new(&choice, "test query", 1)).unwrap(),
        ["muya.usage"]
    );
    assert!(state.get(&Key::new(&choice, "test query", 2)).is_none());
    state.fail(Failure::Failed, now);
    assert!(!state.paused(now));
    state.fail(Failure::Timeout, now);
    assert!(state.paused(now + PAUSE - Duration::from_millis(1)));
    assert!(!state.paused(now + PAUSE));
}

#[tokio::test]
#[ignore = "uses the operator's Claude account; run explicitly for AC2.14"]
async fn haiku_real_weak_queries() {
    let _lock = PROCESS_TESTS.lock().await;
    let env = cli::Environment::current().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let (bin, _) = env
        .resolve(
            SearchCli::Claude,
            cwd.path(),
            Instant::now() + SEARCH_TIMEOUT,
            false,
        )
        .await
        .unwrap();
    let config =
        SearchModel::from_value(json!({"cli":"claude","model":"claude-haiku-5-5"})).unwrap();
    let catalog = catalog();
    let mut failed = Vec::new();
    for (query, expected) in [
        ("fanout", "muya.broadcast"),
        ("rsync", "muya.ssh_scp"),
        ("utilization", "muya.usage"),
        ("unschedule", "muya.schedule_delete"),
        ("unpairing", "muya.bridge_revoke"),
    ] {
        let hits = catalog.index.ranked(query, 20);
        assert!(weak_hits(&hits), "{query}");
        let started = Instant::now();
        let ids = invoke(
            &env,
            &bin,
            &config,
            query,
            &model_candidates(&catalog.entries, &hits),
            started + SEARCH_TIMEOUT,
        )
        .await;
        println!("Haiku query={query} ms={} ids={ids:?}", ms(started));
        if !ids.is_ok_and(|ids| ids.iter().take(3).any(|id| id == expected))
            || started.elapsed() >= SEARCH_TIMEOUT
        {
            failed.push(query);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

#[test]
fn audit_receipt_uses_original_model_and_verified_peer_once() {
    let settings = setting();
    let issued = response(
        &settings,
        Some(vec!["muya.usage".into()]),
        Instant::now(),
        Some(42),
    );
    let record = json!({"via":"search_tools","auditReceipt":issued["auditReceipt"],
        "search":{"model":"arbitrary supplied model","query":"must not be recorded"}});
    assert!(take_audit(&record, Some(43)).is_none());
    let audit = take_audit(&record, Some(42)).unwrap();
    assert_eq!(audit["model"], "haiku");
    assert_eq!(audit["mode"], "model");
    assert!(audit.get("query").is_none());
    assert!(take_audit(&record, Some(42)).is_none());
}

#[tokio::test]
async fn catalogue_change_reinvokes_the_cli() {
    let _lock = PROCESS_TESTS.lock().await;
    let home = tempfile::tempdir().unwrap();
    let env = cli::Environment::fixture(home.path(), home.path());
    let bin = env.fixture_binary(fixture(
        home.path(),
        r#"printf 'call\n' >> "$HOME/calls"
printf '%s' '{"result":"[\"muya.usage\"]"}'"#,
    ));
    let config = setting();
    let usage = catalog()
        .entries
        .iter()
        .find(|entry| entry.id == "muya.usage")
        .unwrap();
    let candidates = [usage];
    let engine = Engine::default();
    for (query, hash) in [("quota", 1), ("  QUOTA ", 1), ("quota", 2)] {
        let started = Instant::now();
        let call = invoke(
            &env,
            &bin,
            &config,
            query,
            &candidates,
            started + Duration::from_secs(5),
        );
        assert_eq!(
            engine
                .rank(Key::new(&config, query, hash), started, call)
                .await
                .unwrap(),
            ["muya.usage"]
        );
    }
    assert_eq!(
        std::fs::read_to_string(home.path().join("calls")).unwrap(),
        "call\ncall\n"
    );
}
