//! AC-19, AC-30: the search table, the held-out table, determinism and the 500-entry latency test.

use muya_tool_catalog::{entries, tokenize, CatalogEntry, Index};
use serde_json::{json, Value};

/// (query, expected id): written for AC-19; none of these is a row of `holdout.json`.
const SEARCH_TABLE: &[(&str, &str)] = &[
    ("run a command on a server", "muya.ssh_run"),
    ("store a password", "muya.add_secret"),
    ("copy a file to a remote host", "muya.ssh_scp"),
    ("send a message to another session", "muya.send_to_session"),
    ("create a scheduled job", "muya.schedule_create"),
    ("talk to my other mac", "muya.bridge_send"),
    ("what sessions are running", "muya.list_sessions"),
    ("open a terminal", "muya.open_terminal"),
    ("call an http api with a secret", "muya.http_request"),
    ("remove a server", "muya.ssh_remove_server"),
    ("list schedules", "muya.schedules_list"),
    ("run a scheduled prompt right now", "muya.schedule_run_now"),
    ("change a server's port", "muya.ssh_update_server"),
    ("read what another session said", "muya.read_session"),
    ("find an earlier conversation about a topic", "muya.search_history"),
    ("where did we decide this in the past", "muya.search_history"),
    ("close a session i opened", "muya.close_session"),
    ("update the value of a secret", "muya.update_secret"),
    ("list the operations i may run", "muya.list_operations"),
    ("show my paired peers", "muya.bridge_peers"),
    ("start listening for peers", "muya.bridge_listen"),
    ("create a pairing invite", "muya.bridge_invite"),
    ("run a command with a stored secret", "muya.run_with_secrets"),
    ("list cyberark psmp profiles", "muya.ssh_list_psmp_profiles"),
    ("close an ssh session", "muya.ssh_session_close"),
    ("change a schedule", "muya.schedule_update"),
    ("start a subagent", "muya.muya_agent"),
];

fn index() -> (Vec<CatalogEntry>, Index) {
    let e = entries();
    let i = Index::new(&e);
    (e.clone(), i)
}

fn top(e: &[CatalogEntry], i: &Index, q: &str, n: usize) -> Vec<String> {
    i.search(q, n).into_iter().map(|k| e[k].id.clone()).collect()
}

#[test]
fn search_table() {
    assert!(SEARCH_TABLE.len() >= 20);
    let (e, i) = index();
    let misses: Vec<String> = SEARCH_TABLE
        .iter()
        .filter(|(q, id)| !top(&e, &i, q, 3).contains(&id.to_string()))
        .map(|(q, id)| format!("{q:?} -> {id}: got {:?}", top(&e, &i, q, 3)))
        .collect();
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

#[test]
fn search_holdout() {
    let rows: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/holdout.json")).unwrap()).unwrap();
    assert!(rows.len() >= 10);
    let (e, i) = index();
    let mut hit = 0;
    for r in &rows {
        let (q, id) = (r["query"].as_str().unwrap(), r["id"].as_str().unwrap());
        assert!(!SEARCH_TABLE.iter().any(|(sq, _)| *sq == q), "holdout row {q:?} is a search_table row");
        let got = top(&e, &i, q, 5);
        if got.iter().any(|g| g == id) {
            hit += 1;
        } else {
            eprintln!("holdout miss: {q:?} -> {id}, got {got:?}");
        }
    }
    println!("holdout: {hit}/{} in the first 5 hits = {:.1} %", rows.len(), 100.0 * hit as f64 / rows.len() as f64);
    assert!(hit * 100 >= rows.len() * 80, "holdout share {hit}/{}", rows.len());
}

#[test]
fn model_skips_every_successful_keyword_query() {
    let (entries, index) = index();
    let holdout: Vec<Value> = serde_json::from_str(include_str!("holdout.json")).unwrap();
    let primary = SEARCH_TABLE.iter().copied().map(|(query, id)| (query, id, 3));
    let held_out = holdout.iter().map(|row| (
        row["query"].as_str().unwrap(), row["id"].as_str().unwrap(), 5,
    ));
    let mut passed = 0;
    let mut min_score = f64::INFINITY;
    for (query, id, limit) in primary.chain(held_out) {
        if top(&entries, &index, query, limit).iter().any(|hit| hit == id) {
            let hits = index.ranked(query, 20);
            assert!(!muya_tool_catalog::weak_hits(&hits), "{query:?}: {hits:?}");
            min_score = min_score.min(hits[0].score);
            passed += 1;
        }
    }
    println!("keyword successes: {passed}, lowest top score: {min_score:.4}");
    for query in ["zxqv", "fanout", "rsync", "utilization", "unschedule", "unpairing"] {
        assert!(muya_tool_catalog::weak_hits(&index.ranked(query, 20)), "{query:?}");
    }
}

#[test]
fn tokens_and_stop_words() {
    assert_eq!(tokenize("ssh_run  A-b, C9!"), ["ssh", "run", "a", "b", "c9"]);
    let (_, i) = index();
    for q in ["", "   ", "!!!", "the of and", "a an the"] {
        assert!(i.search(q, 10).is_empty(), "{q:?}");
    }
}

#[test]
fn ssh_matches_the_whole_group_and_more_than_ten() {
    let (_, i) = index();
    assert!(i.search("ssh", 50).len() > 10);
    assert_eq!(i.search("ssh", 3).len(), 3);
}

#[test]
fn ranking_is_deterministic() {
    let (e, i) = index();
    for q in ["secret", "session", "run", "schedule"] {
        assert_eq!(top(&e, &i, q, 10), top(&e, &i, q, 10));
    }
}

#[test]
#[ignore = "release-mode latency test (AC-30): cargo test --release -p muya-tool-catalog search_500_tools_p95_under_10ms -- --include-ignored"]
fn search_500_tools_p95_under_10ms() {
    let words = ["alpha", "beta", "gamma", "delta", "server", "session", "secret", "run", "list", "open", "close", "remote", "file", "copy"];
    let synthetic: Vec<CatalogEntry> = (0..500)
        .map(|n| {
            let w = |k: usize| words[(n * 7 + k * 3) % words.len()];
            CatalogEntry {
                id: format!("syn.tool_{n}"),
                server: "syn".into(),
                name: format!("tool_{}_{}", w(0), n),
                description: format!("{} {} {} {} {} {} the tool number {n}", w(1), w(2), w(3), w(4), w(5), w(6)),
                input_schema: json!({"type": "object", "properties": {w(7): {"type": "string"}, w(8): {"type": "string"}}}),
                read_only: false,
                destructive: Some(false),
                group: "misc".into(),
            }
        })
        .collect();
    let index = Index::new(&synthetic);
    let queries = ["run a command on a server", "copy a file", "list the sessions", "open remote", "secret alpha beta", "close"];
    let mut times: Vec<std::time::Duration> = Vec::new();
    for round in 0..40 {
        for q in queries {
            let t = std::time::Instant::now();
            let hits = index.search(q, 10);
            times.push(t.elapsed());
            assert!(!hits.is_empty() || round > 0 || q.is_empty());
        }
    }
    times.sort();
    let p95 = times[times.len() * 95 / 100];
    println!("p95 over {} searches of 500 entries: {p95:?}", times.len());
    assert!(p95 < std::time::Duration::from_millis(10), "p95 {p95:?}");
}
