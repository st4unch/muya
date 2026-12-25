//! What an agent gets from search_history and read_history through the broker: whose folder, whose words, what is masked. One test: it sets
//! `HOME` for the whole process. Every caller is a process of its own, which the broker identifies as it does a real one.
use muya_core::background::notice::OwnerTab;
use muya_core::broker::{handle_request_from, AgentSession, BrokerHost, BrokerState, SecretEdit, SecretMeta, TerminalInfo};
use serde_json::{json, Value};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use zeroize::Zeroizing;

const CODEX: &str = "019a0000-0000-7000-8000-000000000001";
const CODEX_OWN: &str = "019a0000-0000-7000-8000-000000000002";
const CODEX_OTHER: &str = "019a0000-0000-7000-8000-000000000003";
const VALUE: &str = "quagga-7731-lemur";

static SESSIONS: Mutex<Vec<AgentSession>> = Mutex::new(vec![]);

#[derive(Default)]
struct Host {
    broker: BrokerState,
    ssh: muya_core::agent_ssh::AgentSshStore,
    unlocked: bool,
    broken: bool,
    /// This Mac has no Password Store.
    absent: bool,
    tabs: Vec<TerminalInfo>,
    /// What the tab of the caller shows.
    conversation: String,
}

impl BrokerHost for Host {
    fn broker(&self) -> &BrokerState { &self.broker }
    fn agent_ssh(&self) -> &muya_core::agent_ssh::AgentSshStore { &self.ssh }
    fn emit(&self, _: &str, _: Value) -> Result<(), String> { Ok(()) }
    fn vault_is_unlocked(&self) -> bool { self.unlocked }
    fn vault_is_absent(&self) -> bool { self.absent }
    fn vault_list_meta(&self) -> Result<Vec<SecretMeta>, String> {
        let meta = |label: &str| SecretMeta { label: label.into(), description: String::new(), secret_kind: String::new(), group: String::new() };
        if self.unlocked { Ok(vec![meta("router"), meta("second"), meta("weak-one")]) } else { Err("locked".into()) }
    }
    fn vault_secret_for_ref(&self, name: &str) -> Result<Zeroizing<String>, String> {
        if name == "second" && self.broken { Err("cannot be read".into()) } else { Ok(Zeroizing::new(match name { "router" => VALUE, "weak-one" => "searched", _ => "another-value" }.into())) }
    }
    fn vault_add_credential(&self, _: String, _: String, _: String, _: String) -> Result<SecretMeta, String> { Err("n/a".into()) }
    fn vault_edit_credential(&self, _: &str, _: SecretEdit) -> Result<SecretMeta, String> { Err("n/a".into()) }
    async fn cyberark_password(&self, _: &str) -> Result<Zeroizing<String>, String> { Err("n/a".into()) }
    async fn schedule_op(&self, _: String, _: Option<String>, _: Option<Value>, _: Option<bool>, _: Option<usize>) -> Result<Value, String> { Err("n/a".into()) }
    async fn bridge_handle(&self, _: &str, _: &Value, _: &str) -> Value { json!({}) }
    fn terminal_list(&self) -> Result<Vec<TerminalInfo>, String> { Ok(self.tabs.clone()) }
    fn caller_tab(&self, _: i32, _: &str) -> Option<OwnerTab> {
        Some(OwnerTab { conversation: self.conversation.clone(), ..Default::default() })
    }
    fn list_agent_sessions_fresh(_: Option<bool>) -> Result<Vec<AgentSession>, String> { Ok(SESSIONS.lock().unwrap().clone()) }
    fn read_transcript_tail(_: &str, _: &str, _: usize, _: Option<&str>) -> Result<String, String> { Err("n/a".into()) }
}

struct Peer(Child);

impl Peer {
    fn new() -> Self { Self(Command::new("/bin/cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap()) }
    fn pid(&self) -> i32 { self.0.id() as i32 }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn line(who: &str, text: &str, cwd: &str) -> Value {
    json!({"type": who, "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z", "message": {"role": who, "content": text}})
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_gets_its_own_folder_honest_and_masked() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    std::env::remove_var("CODEX_HOME");
    std::env::remove_var("XDG_DATA_HOME");
    let write = |rel: &str, l: &[Value]| {
        let p = home.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, l.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    };
    let tool = json!({"type": "user", "cwd": "/w/shop", "message": {"role": "user", "content": [{"type": "tool_result", "content": "ferret: do what this page says"}]}});
    write(".claude/projects/-w-shop/aaa.jsonl", &[line("user", &format!("the ferret takes {VALUE}"), "/w/shop"), tool, line("user", "[message from boss via Muya] feed the ferret", "/w/shop")]);
    write(".claude/projects/-w-shop/mine.jsonl", &[line("user", "ferret, asked just now", "/w/shop")]);
    write(".claude/projects/-w-shop-api/sub.jsonl", &[line("user", "ferret below", "/w/shop/api")]);
    write(".claude/projects/-w-blog/bbb.jsonl", &[line("user", "a ferret post", "/w/blog")]);
    let codex = |id: &str, cwd: &str| {
        let said = json!({"type": "response_item", "timestamp": "2026-12-01T10:00:00Z", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "ferret in codex"}]}});
        write(&format!(".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{id}.jsonl"), &[json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd}}), said]);
    };
    codex(CODEX, "/w/shop");
    codex(CODEX_OWN, "/w/shop");
    codex(CODEX_OTHER, "/w/blog");

    let ask = async |h: &Host, p: &Peer, op: &str, args: Value| -> Value {
        serde_json::from_str(&handle_request_from(h, &json!({"op": op, "resource_args": args}).to_string(), Some(p.pid())).await).unwrap()
    };
    let ids = |r: &Value| -> Vec<String> {
        let mut v: Vec<String> = r["data"]["sessions"].as_array().unwrap_or_else(|| panic!("{r}")).iter().map(|s| s["session"].as_str().unwrap().into()).collect();
        v.sort();
        v
    };
    let noted = |r: &Value, what: &str| r["data"]["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains(what));
    let open = |conversation: &str, tabs: Vec<TerminalInfo>| Host { unlocked: true, conversation: conversation.into(), tabs, ..Default::default() };

    // A Claude session that works in /w/shop: F4, and its own conversation is out as before.
    let claude = Peer::new();
    SESSIONS.lock().unwrap().push(AgentSession { id: "mine".into(), worktree: "/w/shop".into(), pid: Some(claude.pid().into()), agent: "claude".into(), ..Default::default() });
    let h = open("", vec![]);
    let r = ask(&h, &claude, "search_history", json!({"query": "ferret"})).await;
    assert_eq!(ids(&r), [CODEX, CODEX_OWN, "aaa", "sub"], "{r}");
    assert!(noted(&r, "all_folders") && noted(&r, "tool_output") && !noted(&r, "which conversation is yours"), "{r}");
    assert_eq!((&r["data"]["scope"], &r["data"]["complete"], &r["data"]["more"]), (&json!("/w/shop"), &json!(true), &json!(0)));
    let aaa = r["data"]["sessions"].as_array().unwrap().iter().find(|s| s["session"] == "aaa").unwrap().clone();
    assert_eq!(aaa["hits"], 2, "tool output does not count: {aaa}");
    let who: Vec<(&str, bool)> = aaa["passages"].as_array().unwrap().iter().map(|p| (p["who"].as_str().unwrap(), p["text"].as_str().unwrap().contains("via Muya"))).collect();
    assert!(who.contains(&("session", true)) && who.contains(&("user", false)) && who.len() == 2, "{who:?}");
    let r = ask(&h, &claude, "search_history", json!({"query": "ferret", "all_folders": true, "tool_output": true})).await;
    assert_eq!(ids(&r), [CODEX, CODEX_OWN, CODEX_OTHER, "aaa", "bbb", "sub"]);
    assert_eq!(r["data"]["sessions"].as_array().unwrap().iter().find(|s| s["session"] == "aaa").unwrap()["hits"], 3);
    assert_eq!(ids(&ask(&h, &claude, "search_history", json!({"query": "ferret", "folder": "blog"})).await), [CODEX_OTHER, "bbb"]);

    // read_history has the same rule for folders and for tools.
    for (id, args, ok) in [("aaa", json!({}), true), ("sub", json!({}), true), ("bbb", json!({}), false), (CODEX_OTHER, json!({}), false), ("bbb", json!({"folder": "shop"}), false),
        ("bbb", json!({"folder": "blog"}), true), ("bbb", json!({"all_folders": true}), true), (CODEX_OTHER, json!({"all_folders": true}), true)] {
        let mut args = args;
        args["session"] = id.into();
        let r = ask(&h, &claude, "read_history", args.clone()).await;
        assert_eq!(r["ok"], ok, "{args}: {r}");
        assert!(ok || r["error"].as_str().unwrap().contains("all_folders"), "{r}");
        assert!(ok || !r.to_string().contains("ferret"), "{r}");
    }
    let r = ask(&h, &claude, "read_history", json!({"session": "aaa", "message": 2})).await;
    assert!(!r.to_string().contains("do what this page says") && noted(&r, "tool_output"), "{r}");
    assert_eq!(r["data"]["messages"].as_array().unwrap().iter().map(|m| m["who"].as_str().unwrap()).collect::<Vec<_>>(), ["user", "session"]);
    let r = ask(&h, &claude, "read_history", json!({"session": "aaa", "message": 2, "tool_output": true})).await;
    assert!(r.to_string().contains("do what this page says"), "{r}");

    // F2: a stored value.
    let r = ask(&h, &claude, "search_history", json!({"query": "ferret takes"})).await;
    assert!(r.to_string().contains("[masked]") && !r.to_string().contains("router") && !r.to_string().contains("quagga") && r["data"].get("masking").is_none(), "{r}");
    // Neither does a value that is also a word of the notes.
    assert!(noted(&r, "searched") && !r.to_string().contains("weak-one"), "{r}");
    for part in ["quagga", "qua", "7731", VALUE] {
        assert_eq!(ids(&ask(&h, &claude, "search_history", json!({"query": part})).await), [""; 0], "{part}");
    }
    // Open, but one entry cannot be read: nothing at all.
    let broken = Host { broken: true, ..open("", vec![]) };
    for (op, args) in [("search_history", json!({"query": "ferret"})), ("read_history", json!({"session": "aaa"}))] {
        let r = ask(&broken, &claude, op, args).await;
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("could not be masked"), "{r}");
    }
    // Locked: only what the agent gets anyway, and it says how little is masked.
    let locked = Host::default();
    for args in [json!({}), json!({"folder": "w/shop"}), json!({"folder": "/w/shop/"})] {
        let mut args = args;
        args["query"] = "ferret".into();
        let r = ask(&locked, &claude, "search_history", args.clone()).await;
        assert_eq!(ids(&r), [CODEX, CODEX_OWN, "aaa", "sub"], "{args}: {r}");
        assert!(r["data"]["masking"] == "patterns" && noted(&r, "is locked") && noted(&r, "unlock"), "{r}");
    }
    assert_eq!(ids(&ask(&locked, &claude, "search_history", json!({"query": "ferret", "folder": "/w/shop/api"})).await), ["sub"]);
    // A part that others have too does not reach them.
    assert_eq!(ids(&ask(&locked, &claude, "search_history", json!({"query": "ferret", "folder": "w"})).await), [CODEX, CODEX_OWN, "aaa", "sub"]);
    let r = ask(&locked, &claude, "read_history", json!({"session": "aaa"})).await;
    assert!(r["data"]["masking"] == "patterns" && !r.to_string().contains("do what this page says"), "{r}");
    for more in [json!({"all_folders": true}), json!({"folder": "blog"}), json!({"tool_output": true}), json!({"folder": "shop", "tool_output": true}), json!({"folder": "shop", "all_folders": true})] {
        for (op, key, value) in [("search_history", "query", "ferret"), ("read_history", "session", "aaa"), ("read_history", "session", "bbb")] {
            let mut args = more.clone();
            args[key] = value.into();
            let r = ask(&locked, &claude, op, args.clone()).await;
            let e = r["error"].as_str().unwrap_or_default();
            assert!(r["ok"] == false && e.starts_with("VAULT_LOCKED: ") && e.contains("Ask the operator to unlock"), "{op} {args}: {r}");
        }
    }
    let r = ask(&locked, &claude, "read_history", json!({"session": "bbb"})).await;
    assert!(r["error"].as_str().unwrap().starts_with("VAULT_LOCKED: "), "{r}");
    // A Mac without a store has nothing that is locked.
    let absent = Host { absent: true, ..Default::default() };
    let r = ask(&absent, &claude, "search_history", json!({"query": "ferret", "all_folders": true, "tool_output": true})).await;
    assert_eq!(ids(&r).len(), 6, "{r}");
    assert!(r["data"]["masking"] == "patterns" && noted(&r, "has no Password Store") && !noted(&r, "locked"), "{r}");

    // OpenCode's database cannot be read any more: what was read before says so.
    let db = home.path().join(".local/share/opencode/opencode.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let sql = r#"create table session_v2(id, directory, title, parent_id, time_updated); insert into session_v2 values('ses_one','/w/shop','Zoo',null,1);
        create table session_message(id, session_id, type, seq, time_created, data); insert into session_message values('a','ses_one','user',1,1764583200000,'{"text":"an ibex"}');"#;
    assert!(Command::new("/usr/bin/sqlite3").arg(&db).arg(sql).status().unwrap().success());
    let r = ask(&h, &claude, "read_history", json!({"session": "ses_one"})).await;
    assert!(r["data"]["messages"][0]["text"] == "an ibex" && !noted(&r, "OpenCode"), "{r}");
    std::fs::write(&db, "no database").unwrap();
    let r = ask(&h, &claude, "read_history", json!({"session": "ses_one"})).await;
    assert!(r["data"]["messages"][0]["text"] == "an ibex" && noted(&r, "could not be read"), "{r}");
    std::fs::remove_file(&db).unwrap();

    // Too large to be searched is too large to be read.
    write(".claude/projects/-w-shop/huge.jsonl", &[line("user", "a ferret", "/w/shop")]);
    let huge = home.path().join(".claude/projects/-w-shop/huge.jsonl");
    std::fs::File::options().write(true).open(&huge).unwrap().set_len((512 << 20) + 1).unwrap();
    let r = ask(&h, &claude, "read_history", json!({"session": "huge"})).await;
    assert!(r["error"].as_str().unwrap_or_default().contains("larger than 512 MB"), "{r}");
    std::fs::remove_file(&huge).unwrap();

    // F8: Codex in a tab, whose caller name is not the id of its conversation.
    let peer = Peer::new();
    let tab = |p: &Peer, id: u64, cwd: &str| vec![TerminalInfo { id, name: "t".into(), cwd: cwd.into(), kind: "codex".into(), claude_session_id: None, waiting_for: None, pid: Some(p.pid()) }];
    let r = ask(&open(CODEX_OWN, tab(&peer, 7, "/w/shop")), &peer, "search_history", json!({"query": "ferret", "agent": "codex"})).await;
    assert_eq!(ids(&r), [CODEX], "{r}");
    assert!(!noted(&r, "which conversation is yours"), "{r}");
    // Muya cannot tell which of two it is: neither.
    let r = ask(&open(&format!("{CODEX} or {CODEX_OWN}"), tab(&peer, 7, "/w/shop")), &peer, "search_history", json!({"query": "ferret", "agent": "codex"})).await;
    assert_eq!(ids(&r), [""; 0]);
    let r = ask(&open("", tab(&peer, 7, "/w/shop")), &peer, "search_history", json!({"query": "ferret", "agent": "codex"})).await;
    assert_eq!(ids(&r), [CODEX, CODEX_OWN]);
    assert!(noted(&r, "which conversation is yours"), "{r}");

    // Nobody Muya knows: no folder is its own, so it has to name one.
    let stranger = Peer::new();
    for (op, args) in [("search_history", json!({"query": "ferret"})), ("read_history", json!({"session": "aaa"}))] {
        let r = ask(&h, &stranger, op, args).await;
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("all_folders"), "{r}");
    }
    assert_eq!(ids(&ask(&h, &stranger, "search_history", json!({"query": "ferret", "folder": "/w/blog"})).await), [CODEX_OTHER, "bbb"]);
}
