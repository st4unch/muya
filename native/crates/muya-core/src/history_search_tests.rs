use super::*;
use serde_json::json;

struct Home {
    dir: tempfile::TempDir,
    places: Places,
}

fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("claude/p");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(dir.path().join("codex/2026/12/01")).unwrap();
    let places = Places {
        claude: Box::new(move |r| Some(root.join(format!("{}.jsonl", r.id))).filter(|p| p.is_file())),
        codex: Some(dir.path().join("codex")),
        opencode: Some(dir.path().join("opencode.db")),
    };
    Home { dir, places }
}

fn said(who: &str, text: &str) -> Value {
    json!({"type": who, "timestamp": "2026-12-01T10:00:00.000Z", "message": {"role": who, "content": [{"type": "text", "text": text}]}})
}

fn tool(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": [{"type": "text", "text": text}]}]}})
}

const CODEX: &str = "019a0000-0000-7000-8000-000000000001";

impl Home {
    fn claude(&self, id: &str, lines: &[Value]) {
        std::fs::write(self.dir.path().join(format!("claude/p/{id}.jsonl")), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
    fn codex(&self, lines: &[Value]) {
        std::fs::write(self.dir.path().join(format!("codex/2026/12/01/rollout-2026-12-01T10-00-00-{CODEX}.jsonl")), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
    fn sql(&self, sql: &str) {
        let ok = std::process::Command::new("/usr/bin/sqlite3").args(["-init", "/dev/null"]).arg(self.places.opencode.as_ref().unwrap()).arg(sql).status().unwrap().success();
        assert!(ok, "{sql}");
    }
    fn refs(&self) -> Vec<SessionRef> {
        let ids = std::fs::read_dir(self.dir.path().join("claude/p")).unwrap().flatten().map(|e| e.path().file_stem().unwrap().to_string_lossy().into_owned());
        ids.map(|id| SessionRef { id, ..Default::default() }).collect()
    }
    fn search(&self, q: &str) -> Vec<Match> {
        search_in(&self.places, q, &[], self.refs(), true, &|| false)
    }
    fn ids(&self, q: &str) -> Vec<String> {
        self.search(q).into_iter().map(|m| m.session_id).collect()
    }
}

fn codex_said(who: &str, text: &str) -> Value {
    json!({"type": "response_item", "timestamp": "2026-12-01T10:00:00Z", "payload": {"type": "message", "role": who, "content": [{"type": "input_text", "text": text}]}})
}

fn opencode_tables(h: &Home) {
    h.sql("create table session_message(id, session_id, type, seq, time_created, data); create table message(id, session_id, data); create table part(id, message_id, session_id, time_created, data);");
    h.sql(r#"create table session_v2(id, directory, title, parent_id, time_updated); create table session(id, directory, title, parent_id, time_updated);
        insert into session_v2 values('ses_new','/w/zoo','Water birds',null,1796119200000); insert into session values('ses_old','/w/alps','',null,5),('ses_sub','/w/alps','x','ses_old',5);
        insert into message values('s','ses_sub','{"role":"user"}'); insert into part values('s','s','ses_sub',5,'{"type":"text","text":"a helper about ibex"}')"#);
    h.sql(r#"insert into session_message values('a','ses_new','user',1,1764583200000,'{"text":"the walrus asks"}'),('b','ses_new','assistant',2,1764583200001,'{"content":[{"type":"reasoning","text":"hidden thought"},{"type":"text","text":"a pelican answers"}]}');"#);
    h.sql(r#"insert into message values('m','ses_old','{"role":"user"}'),('n','ses_new','{"role":"user"}'); insert into part values('p','m','ses_old',5,'{"type":"text","text":"an old ibex"}'),('q','n','ses_new',5,'{"type":"text","text":"a stale copy"}');"#);
}

#[test]
fn a_word_is_found_in_the_conversations_of_all_three_agents() {
    let h = home();
    h.claude("c1", &[said("user", "please fix the zebra parser"), said("assistant", "done")]);
    h.codex(&[json!({"type": "session_meta", "payload": {"id": CODEX, "cwd": "/w/codex"}}), codex_said("user", "<environment_context>okapi</environment_context>"), codex_said("developer", "gnu"), codex_said("user", "look at the giraffe"),
        json!({"type": "response_item", "payload": {"type": "custom_tool_call_output", "output": [{"type": "text", "text": "marmot output"}]}})]);
    opencode_tables(&h);
    for (word, id, agent) in [("zebra", "c1", "claude"), ("giraffe", CODEX, "codex"), ("marmot", CODEX, "codex"), ("walrus", "ses_new", "opencode"), ("pelican", "ses_new", "opencode"), ("ibex", "ses_old", "opencode")] {
        let m = h.search(word);
        assert_eq!(m.iter().map(|m| (m.session_id.as_str(), m.agent)).collect::<Vec<_>>(), [(id, agent)], "{word}");
        assert!(m[0].passages[0].snippet.contains(word), "{word}");
    }
    // What the programs add themselves, and thoughts, were said by nobody. The older copy of a conversation is not used.
    for word in ["okapi", "gnu", "hidden", "stale"] {
        assert_eq!(h.ids(word), [""; 0], "{word}");
    }
    // One that its program did not list brings its own entry; a listed one does not.
    let m = h.search("birds pelican").remove(0);
    let e = m.entry.unwrap();
    assert_eq!((e.cwd.as_str(), e.name.as_deref(), e.agent.as_str(), e.last_modified), ("/w/zoo", Some("Water birds"), "opencode", 1796119200000));
    assert!(e.resume_command.unwrap().contains("ses_new") && h.search("zebra")[0].entry.is_none());
    let e = h.search("giraffe").remove(0).entry.unwrap();
    assert_eq!((e.cwd.as_str(), e.resume_command.unwrap()), ("/w/codex", format!("codex resume {CODEX}")));
    let listed = [SessionRef { id: CODEX.into(), agent: Some("codex".into()), ..Default::default() }];
    assert!(search_in(&h.places, "giraffe", &listed, vec![], true, &|| false)[0].entry.is_none());
    let p = &h.search("giraffe")[0].passages[0];
    assert_eq!((p.message, p.role, p.at), (4, Role::User, Some(1796119200000)));
}

#[test]
fn all_words_must_occur_anywhere_and_a_phrase_as_it_is() {
    let h = home();
    h.claude("apart", &[said("user", "the vault is locked"), said("assistant", "it has a\n  timeout of five minutes")]);
    h.claude("one", &[said("user", "only the vault here")]);
    assert_eq!(h.ids("timeout vault"), ["apart"]);
    assert_eq!(h.ids("\"vault timeout\""), [""; 0]);
    assert_eq!(h.ids("\"a timeout OF five\""), ["apart"], "also across a line break");
    assert_eq!(h.ids("\"timeout of\" locked"), ["apart"]);
    // Each word has its passage.
    let m = h.search("timeout vault").remove(0);
    assert_eq!(m.passages.iter().map(|p| p.message).collect::<std::collections::HashSet<_>>(), [1, 2].into());
    for q in ["", " ", "a", "\"", "\"\"", "a b"] {
        assert_eq!(h.ids(q), [""; 0], "{q:?}");
    }
}

#[test]
fn case_accents_and_the_four_forms_of_i_do_not_matter() {
    let h = home();
    h.claude("tr", &[said("user", "Sonra ÇALIŞTI, İSTANBUL ve ISPARTA; güvenlik ığdır")]);
    h.claude("nfd", &[said("user", "cafe\u{301} s\u{327}ifre \"quoted\\path\"")]);
    for q in ["calisti", "çalıştı", "ÇALIŞTI", "istanbul", "ISTANBUL", "İstanbul", "ısparta", "isparta", "GUVENLIK", "igdir"] {
        assert_eq!(h.ids(q), ["tr"], "{q}");
    }
    for q in ["café", "cafe", "şifre", "quoted\\path"] {
        assert_eq!(h.ids(q), ["nfd"], "{q}");
    }
    // The snippet is the text as it was written, and cutting it never splits a letter.
    let long = format!("{} İğne {}", "ıİşğ ".repeat(80), "çöü€😀 ".repeat(80));
    h.claude("long", &[said("user", &long)]);
    let s = &h.search("igne")[0].passages[0].snippet;
    assert!(s.contains("İğne") && s.starts_with('…') && s.ends_with('…'), "{s}");
}

#[test]
fn the_words_are_marked_where_a_mac_app_counts_them() {
    let marked = |text: &str, q: &str| -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        marks(text, &Query::new(q).unwrap()).iter().map(|[a, n]| String::from_utf16(&units[*a as usize..(*a + *n) as usize]).unwrap()).collect()
    };
    assert_eq!(marked("😀 ÇALIŞTI, sonra çalıştı ve İyi", "calisti iyi"), ["ÇALIŞTI", "çalıştı", "İyi"]);
    assert_eq!(marked("a time\n   out here", "\"time out\""), ["time\n   out"]);
    assert_eq!(marked("cafe\u{301}s", "cafe"), ["cafe\u{301}"]);
    assert_eq!(marked("abcabc", "abc bca"), ["abcabc"], "one, not three that overlap");
    assert_eq!(marked("nothing", "vault"), [""; 0]);
}

#[test]
fn the_conversation_about_it_is_above_the_one_that_mentions_it() {
    let h = home();
    h.claude("tool", &vec![tool("grep: backup failed in backup.log"); 30]);
    h.claude("apart", &[said("user", "make a backup"), said("assistant", "the upload failed")]);
    h.claude("same", &[said("user", "why has the backup failed?")]);
    assert_eq!(h.ids("backup failed"), ["same", "apart", "tool"]);
    let named = [SessionRef { id: "apart".into(), name: Some("Backup failed at night".into()), ..Default::default() }];
    let m = search_in(&h.places, "backup failed", &named, h.refs(), true, &|| false);
    assert_eq!(m.iter().map(|m| m.session_id.as_str()).collect::<Vec<_>>(), ["apart", "same", "tool"]);
    // The conversation comes first inside a session too.
    h.claude("both", &[said("user", "the quokka"), tool("quokka"), tool("quokka quokka quokka")]);
    assert_eq!(h.search("quokka")[0].passages.iter().map(|p| p.role).collect::<Vec<_>>(), [Role::User, Role::Tool, Role::Tool]);
    assert_eq!(h.search("quokka")[0].match_count, 3);
}

#[test]
fn the_name_and_the_folder_count_as_words() {
    let h = home();
    h.claude("x", &[said("user", "raise the limit")]);
    let r = [SessionRef { id: "x".into(), cwd: "/w/payments".into(), name: Some("Çeyrek sonu".into()), ..Default::default() }];
    let find = |q: &str| search_in(&h.places, q, &r, vec![], false, &|| false).len();
    assert_eq!(find("payments limit"), 1);
    // Long ago in a long conversation, with the other word only in the name.
    let mut l: Vec<Value> = (0..900).map(|i| said("user", &format!("step {i} of nothing"))).collect();
    l[101] = said("assistant", "because the token expires");
    h.claude("long", &l);
    let long = [SessionRef { id: "long".into(), cwd: "/w/other".into(), name: Some("Storage migration".into()), ..Default::default() }];
    assert_eq!(search_in(&h.places, "storage token", &long, vec![], true, &|| false).len(), 1);
    assert_eq!((find("payments limit"), find("ceyrek limit"), find("payments"), find("payments nothing")), (1, 1, 1, 0));
}

#[test]
fn broken_histories_are_no_error() {
    let h = home();
    h.claude("ok", &[said("user", "narwhal")]);
    std::fs::write(h.dir.path().join("claude/p/cut.jsonl"), b"{\"type\":\"user\",\"message\":{\"content\":\"narwhal\n\xff\xfe narwhal\n\nnull\n").unwrap();
    std::fs::write(h.places.opencode.as_ref().unwrap(), "narwhal, not a database").unwrap();
    assert_eq!(h.ids("narwhal"), ["ok"]);
    let empty = Places { claude: Box::new(|_| None), codex: None, opencode: None };
    assert!(search_in(&empty, "narwhal", &[], vec![], true, &|| false).is_empty());
}

#[test]
fn a_changed_file_is_read_again_and_a_stopped_search_is_not_remembered() {
    let h = home();
    h.claude("c", &[said("user", "first")]);
    assert_eq!(h.ids("second"), [""; 0]);
    h.claude("c", &[said("user", "first"), said("user", "then the second")]);
    assert_eq!(h.ids("second"), ["c"]);
    assert!(search_in(&h.places, "then", &[], h.refs(), true, &|| true).is_empty());
    assert_eq!(h.ids("then"), ["c"]);
}

#[test]
fn reading_around_a_passage() {
    let h = home();
    let mut l: Vec<Value> = (1..=40).map(|i| said(if i % 2 == 1 { "user" } else { "assistant" }, &format!("turn {i}"))).collect();
    l[19] = tool("the tool said heron");
    h.claude("c", &l);
    let r = SessionRef { id: "c".into(), ..Default::default() };
    let read = |m: Option<u64>, n: usize| { let a = around_in(&h.places, &r, m, n).unwrap(); (a.messages.iter().map(|t| t.message).collect::<Vec<_>>(), a.earlier, a.later) };
    let hit = h.search("heron")[0].passages[0].message;
    assert_eq!(hit, 20);
    assert_eq!(read(Some(hit), 6), (vec![17, 18, 19, 20, 21, 22], true, true));
    assert_eq!(read(Some(30), 4), (vec![28, 29, 30, 31], true, true));
    assert_eq!(read(Some(19), 4), (vec![17, 18, 19, 21], true, true), "tool output only when asked for");
    assert_eq!(read(Some(1), 4), (vec![1, 2], false, true));
    assert_eq!(read(None, 3), (vec![38, 39, 40], true, false));
    assert_eq!(read(None, 400).0.len(), 39);
    assert_eq!(read(Some(30), 1), (vec![30], true, true));
    let hits = |r: &SessionRef, q: &str| hits_in(&h.places, r, &Query::new(q).unwrap());
    assert_eq!((hits(&r, "heron"), hits(&r, "turn 33"), hits(&r, "absent")), (vec![20], vec![33], vec![]));
    assert_eq!(hits(&r, "turn heron").len(), 40, "apart: every message with one of them");
    opencode_tables(&h);
    let o = SessionRef { id: "ses_new".into(), agent: Some("opencode".into()), ..Default::default() };
    assert_eq!(around_in(&h.places, &o, Some(2), 1).unwrap().messages[0].text, "a pelican answers");
    assert_eq!(around_in(&h.places, &o, None, 10).unwrap().messages.len(), 2);
    h.codex(&[codex_said("user", "hello"), codex_said("assistant", "hi")]);
    let c = SessionRef { id: CODEX.into(), agent: Some("codex".into()), ..Default::default() };
    assert_eq!(around_in(&h.places, &c, None, 10).unwrap().messages.len(), 2);
    assert!(around_in(&h.places, &SessionRef { id: "none".into(), ..Default::default() }, None, 10).is_err());
}

/// `MUYA_SEARCH_FILES=600 MUYA_SEARCH_MB=1024 cargo test --release -p muya-core --lib history_search::tests::speed -- --ignored --nocapture`
#[test]
#[ignore = "writes about 1 GB"]
fn speed() {
    let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (files, bytes) = (env("MUYA_SEARCH_FILES", 600), env("MUYA_SEARCH_MB", 1024) << 20);
    let h = home();
    let words = ["değişiklik", "function", "return", "error", "the", "path", "çalışma", "import", "value", "server", "0x3f", "test"];
    let text = |seed: usize, n: usize| (0..n).map(|i| words[(i * 7 + seed * 13 + i * i) % words.len()]).collect::<Vec<_>>().join(" ");
    for f in 0..files {
        let mut l = Vec::new();
        let mut size = 0;
        while size < bytes / files {
            let i = l.len();
            l.push(match i % 4 { 0 => said("user", &text(f + i, 30)), 1 => said("assistant", &text(f + i, 80)), _ => tool(&text(f + i, 900)) });
            size += l[i].to_string().len();
        }
        if f % 50 == 0 {
            l.push(said("user", "the rare pangolin sits here"));
        }
        h.claude(&format!("s{f}"), &l);
    }
    let size: u64 = h.refs().iter().map(|r| std::fs::metadata((h.places.claude)(r).unwrap()).unwrap().len()).sum();
    println!("{files} files, {} MB", size >> 20);
    for q in ["pangolin", "pangolin rare", "sunucu yok", "server error", "server error"] {
        let t = std::time::Instant::now();
        let n = h.search(q).len();
        println!("{q:16} {n:4} sessions {:6} ms", t.elapsed().as_millis());
    }
}
