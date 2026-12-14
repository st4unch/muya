//! A Codex whose app-server never answers must not hold up the session list: the first caller waits about a second at most,
//! later callers are not held at all. Own test binary: `codex::usable()` caches the binary it finds for the whole process, so
//! this one has to choose its PATH before anything asks.
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn a_codex_app_server_that_never_answers_costs_the_listing_at_most_the_first_wait() {
    let dir = std::env::temp_dir().join(format!("muya-slow-codex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("codex");
    // `app-server --help` answers (the capability probe); the real app-server run reads stdin and never replies.
    std::fs::write(
        &bin,
        "#!/bin/sh\nif [ \"$2\" = \"--help\" ]; then exit 0; fi\nsleep 20\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{old}", dir.display()));
    std::env::set_var("HOME", &dir);

    assert!(
        muya_core::codex::usable().is_some(),
        "the fake codex passes the capability probe"
    );
    let t = Instant::now();
    let first = muya_core::codex::list_sessions();
    assert!(first.is_empty());
    assert!(
        t.elapsed() < Duration::from_millis(2500),
        "first call took {:?}",
        t.elapsed()
    );
    // The same through the combined listing (Claude may be absent here; Codex alone must not hold it).
    for _ in 0..3 {
        let t = Instant::now();
        let _ = muya_core::agents::list_agent_sessions_fresh(Some(true));
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "listing took {:?} behind a silent Codex",
            t.elapsed()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
