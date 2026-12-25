//! What agents and the app ask of the histories, on a home of its own. One test: it sets `HOME` for the whole process.
use muya_core::history_search::{around, search_page, tool_read, tool_search};
use muya_core::sessions::SessionRef;
use serde_json::{json, Value};

const CODEX: &str = "019a0000-0000-7000-8000-000000000001";

fn said(text: &str, cwd: &str) -> Value {
    json!({"type": "user", "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "user", "content": text}})
}

#[test]
fn an_agent_searches_and_reads() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    std::env::remove_var("CODEX_HOME");
    std::env::remove_var("XDG_DATA_HOME");
    let write = |rel: &str, l: &[Value]| {
        let p = home.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, l.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    };
    write(".claude/projects/-w-shop/aaa.jsonl", &[said("the ferret invoice", "/w/shop")]);
    write(".claude/projects/-w-blog/bbb.jsonl", &[said("a ferret post", "/w/blog")]);
    let codex = json!({"type": "response_item", "timestamp": "2026-12-01T10:00:00Z", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "ferret in codex"}]}});
    write(&format!(".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{CODEX}.jsonl"), &[json!({"type": "session_meta", "payload": {"id": CODEX, "cwd": "/w/shop"}}), codex]);
    let find = |args: Value, own: &str| -> Vec<String> {
        let r = tool_search(args, own).unwrap();
        let mut v: Vec<String> = r["sessions"].as_array().unwrap().iter().map(|s| s["session"].as_str().unwrap().into()).collect();
        v.sort();
        v
    };
    assert_eq!(find(json!({"query": "ferret"}), ""), [CODEX, "aaa", "bbb"]);
    assert_eq!(find(json!({"query": "ferret"}), "aaa"), [CODEX, "bbb"], "not the one who asks");
    assert_eq!(find(json!({"query": "ferret", "agent": "codex"}), ""), [CODEX]);
    assert_eq!(find(json!({"query": "ferret", "folder": "/w/shop/"}), ""), [CODEX, "aaa"]);
    assert_eq!(find(json!({"query": "ferret", "days": 1}), "").len(), 3);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
    std::fs::File::options().write(true).open(home.path().join(".claude/projects/-w-blog/bbb.jsonl")).unwrap().set_modified(old).unwrap();
    assert_eq!(find(json!({"query": "ferret", "days": 1}), ""), [CODEX, "aaa"]);
    let one = tool_search(json!({"query": "ferret", "limit": 1}), "").unwrap();
    assert_eq!((one["sessions"].as_array().unwrap().len(), &one["more"]), (1, &json!(2)));
    let hit = tool_search(json!({"query": "ferret codex"}), "").unwrap()["sessions"][0].clone();
    assert_eq!((&hit["agent"], &hit["folder"], &hit["passages"][0]["who"]), (&json!("codex"), &json!("/w/shop"), &json!("user")));
    let read = tool_read(json!({"session": hit["session"], "message": hit["passages"][0]["message"], "limit": 1})).unwrap();
    assert!(read["messages"][0]["text"] == "ferret in codex" && read["agent"] == "codex", "{read}");
    for bad in [json!({"session": "../aaa"}), json!({"session": "zzz"}), json!({"session": "aaa", "path": "/etc/hosts"})] {
        assert!(tool_read(bad.clone()).is_err(), "{bad}");
    }
    for bad in [json!({"query": " "}), json!({"query": "xx", "agent": "pi"}), json!({})] {
        assert!(tool_search(bad.clone(), "").is_err(), "{bad}");
    }

    // A path outside of the histories is not opened, whichever agent it is said to be of.
    write("secret.jsonl", &[said("narwhal", "/w")]);
    std::os::unix::fs::symlink(home.path().join("secret.jsonl"), home.path().join(".claude/projects/-w-shop/link.jsonl")).unwrap();
    let go = std::sync::atomic::AtomicBool::new(false);
    for path in ["secret.jsonl", ".claude/projects/-w-shop/link.jsonl"] {
        for agent in ["claude", "codex", "opencode", "other"] {
            let r = SessionRef { id: "secret".into(), path: Some(home.path().join(path).to_string_lossy().into_owned()), agent: Some(agent.into()), ..Default::default() };
            assert!(search_page("narwhal", &[r.clone()], true, &go).is_empty(), "{agent}");
            assert!(around(&r, None, 10, None).is_err(), "{agent}");
        }
    }

    // An agent that searches at the same time does not end the search of the app.
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| while !done.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = tool_search(json!({"query": "ferret"}), "");
        });
        for i in 0..50 {
            assert_eq!(search_page(&format!("\"ferret\" {}", ["post", "blog", "a post"][i % 3]), &[], true, &go).len(), usize::from(i % 3 != 1), "{i}");
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}
