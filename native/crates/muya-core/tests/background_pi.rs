//! Background Pi worker against a fake `pi` that speaks its RPC protocol, and Pi's setup against a fake `node` and `npm`
//! (docs/prd-background-agents.md AC9). No login, no network. The test with the real Pi is `#[ignore]`d.
use muya_core::background::pi::{args, Spec};
use muya_core::background::pi_setup::{env_from, link, node_in, reason, PiHome, PiSetup};
use muya_core::background::worker::Worker;
use muya_core::background::manager::Wanted;
use muya_core::background::roles::Files;
use muya_core::background::{Permission, Snapshot, State};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_LOG"
case "$FAKE_GATE" in
  silent) ;;
  broken) echo '{"type":"extension_error","extensionPath":"gate.js","event":"session_start","error":"x"}';;
  missing) echo 'Error: Failed to load extension' >&2; exit 1;;
  *) [ -n "$FAKE_GATE" ] && sleep "$FAKE_GATE"; echo '{"type":"extension_ui_request","id":"g","method":"setStatus","statusKey":"muya-gate","statusText":"ready"}';;
esac
say() { echo '{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"'"$1"'"}],"stopReason":"stop","usage":{"input":10,"output":3,"cacheRead":20,"cacheWrite":0}}}'; }
settled() { echo '{"type":"agent_settled","aborted":false}'; }
ask() { printf '%s\n' '{"type":"extension_ui_request","id":"'$1'","method":"confirm","title":"muya-ask","message":"{\"tool\":\"bash\",\"input\":{\"command\":\"touch '$1'\"}}"}'; }
n=0
while IFS= read -r line; do
  echo "$line" >> "$FAKE_LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  ok() { echo '{"id":"'$id'","type":"response","command":"prompt","success":true,"data":{"disposition":"'$1'"}}'; }
  case "$line" in
    *'"type":"clear_queue"'*) echo '{"type":"queue_update","steering":[],"followUp":[]}';;
    *'"type":"abort"'*) echo '{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"aborted","errorMessage":"aborted"}}'; settled;;
    *'"confirmed":true'*) say allowed; settled;;
    *'"confirmed":false'*) say denied; settled;;
    *'"cancelled":true'*) say cancelled; settled;;
    *STEER*) ok queued; echo '{"type":"queue_update","steering":["STEER"],"followUp":[]}'; sleep 0.3; echo '{"type":"queue_update","steering":[],"followUp":[]}'; say steered; settled;;
    *ASK*) ok started; echo '{"type":"agent_start"}'; ask p1;;
    *OTHERUI*) ok started; echo '{"type":"extension_ui_request","id":"u1","method":"confirm","title":"Trust?","message":"x"}';;
    *LONG*) ok started; echo '{"type":"agent_start"}'; say 'thinking';;
    *NOKEY*) printf '%s\n' '{"id":"'$id'","type":"response","command":"prompt","success":false,"error":"No API key found for openai.\n\nUse /login. See:\n /x/y"}';;
    *SHARED*) ok started; echo '{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"OpenAI API error (429): subscription_sharing_usage_limit_exceeded The ChatGPT user has reached their Subscription Sharing usage limit."}}'; settled;;
    *LIMIT*) ok started; echo '{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"usage limit reached"}}'; settled;;
    *DIE*) ok started; echo 'boom: out of luck' >&2; exit 3;;
    *) ok started; say 'done'; settled;;
  esac
done
"#;

struct Rig {
    dir: tempfile::TempDir,
    spec: Spec,
}

fn script(path: &Path, text: &str) -> String {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

fn rig(gate: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let bin = script(&dir.path().join("pi"), FAKE);
    let spec = Spec {
        command: vec![bin],
        home: PiHome::new(&dir.path().join("home")),
        cwd: dir.path().to_string_lossy().into_owned(),
        env: [("PATH", "/usr/bin:/bin"), ("FAKE_LOG", dir.path().join("log").to_str().unwrap()), ("FAKE_GATE", gate)].map(|(k, v)| (k.into(), v.into())).to_vec(),
        model: "openai/gpt-x".into(),
        project_rules: false,
        permission: Permission::Auto,
        role_text: String::new(),
        files: Files::Change,
        thinking: String::new(),
        tools: false,
        gate_limit: Duration::from_millis(if gate == "silent" { 700 } else { 20_000 }),
    };
    Rig { dir, spec }
}

fn log(r: &Rig) -> String {
    std::fs::read_to_string(r.dir.path().join("log")).unwrap_or_default()
}

fn wait(w: &Worker, what: &str, ok: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let s = w.snapshot();
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}: {s:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn reply(w: &Worker, text: &str) -> Snapshot {
    wait(w, text, |s| s.state == State::Idle && s.last_reply == text)
}

#[test]
fn the_arguments_load_only_the_gate() {
    let mut spec = rig("").spec;
    let a = args(&spec, "sid-1");
    let has = |a: &[String], k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
    assert!(has(&a, "--session-id", "sid-1") && has(&a, "--model", "openai/gpt-x") && has(&a, "--mode", "rpc"));
    assert!(has(&a, "--extension", &spec.home.gate().to_string_lossy()));
    for f in ["--no-extensions", "--no-mcp", "--no-skills", "--no-approve", "--no-context-files", "--offline"] {
        assert!(a.iter().any(|x| x == f), "{f}");
    }
    assert!(!a.iter().any(|x| x == "--approve" || x == "-a"));
    // Pi would download these two: only offered when they are here.
    assert!(has(&a, "--tools", "read,bash,edit,write,ls,bash_outside"));
    assert!(a.iter().any(|x| x.contains("no network")), "the agent knows its limits");
    use muya_core::background::worker::Engine;
    let env = |s: &Spec| s.launch("sid-1", false).env.into_iter().any(|(k, v)| k == "MUYA_SANDBOX" && v.contains("(deny default)"));
    assert!(env(&spec));
    spec.permission = Permission::Ask;
    assert!(!env(&spec) && !args(&spec, "sid-1").iter().any(|x| x.contains("no network") || x.contains("bash_outside")));
    spec.project_rules = true;
    spec.model = String::new();
    let a = args(&spec, "sid-1");
    assert!(!a.iter().any(|x| x == "--no-context-files" || x == "--model"));
}

#[test]
fn no_task_is_sent_before_the_gate_reports_in() {
    let r = rig("0.4");
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("hello").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!log(&r).contains("hello"), "sent early");
    assert_eq!(w.snapshot().unread, 1);
    let s = reply(&w, "done");
    assert!(s.has_history && s.unread == 0 && s.error.is_none(), "{s:?}");
    assert!(!log(&r).lines().next().unwrap().contains("hello"), "the task must not be an argument");
}

#[test]
fn without_the_gate_the_agent_fails_and_never_gets_its_task() {
    for (gate, why) in [("silent", "permission check"), ("broken", "permission check"), ("missing", "Failed to load extension")] {
        let r = rig(gate);
        let w = Worker::start(&r.spec, None).unwrap();
        let _ = w.send("secret task");
        let s = wait(&w, gate, |s| s.state == State::Failed);
        assert!(s.error.as_deref().unwrap_or_default().contains(why), "{gate}: {s:?}");
        assert!(!log(&r).contains("secret task"), "{gate}");
        assert!(w.send("again").is_err());
    }
}

#[test]
fn a_question_waits_and_the_answer_names_it() {
    let r = rig("");
    let w = Worker::start(&r.spec, None).unwrap();
    for (allow, text) in [(true, "allowed"), (false, "denied")] {
        w.send("ASK").unwrap();
        let s = wait(&w, "the question", |s| s.state == State::Waiting);
        assert_eq!((s.asks[0].tool.as_str(), &s.asks[0].input), ("bash", &json!({"command": "touch p1"})));
        assert!(w.answer("other", true).is_err());
        w.answer("p1", allow).unwrap();
        reply(&w, text);
    }
    // A dialog that is not the gate's is never shown as a permission.
    w.send("OTHERUI").unwrap();
    reply(&w, "cancelled");
}

#[test]
fn messages_while_working_stop_and_errors() {
    let r = rig("");
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("LONG").unwrap();
    wait(&w, "work", |s| s.state == State::Working && s.last_reply == "thinking");
    w.send("STEER").unwrap();
    wait(&w, "the queue", |s| s.state == State::Working && s.unread == 1);
    assert_eq!(reply(&w, "steered").unread, 0);
    w.send("ASK").unwrap();
    wait(&w, "the question", |s| s.state == State::Waiting);
    w.stop().unwrap();
    let s = wait(&w, "stopped", |s| s.state == State::Idle);
    assert!(s.asks.is_empty() && s.error.is_none(), "{s:?}");
    w.send("NOKEY").unwrap();
    let s = wait(&w, "no key", |s| s.error.is_some());
    assert_eq!((s.state, s.error.as_deref()), (State::Idle, Some("No API key found for openai.")));
    w.send("LIMIT").unwrap();
    wait(&w, "limit", |s| s.state == State::Idle && s.error.as_deref() == Some("usage limit reached"));
    w.send("fine").unwrap();
    assert!(reply(&w, "done").error.is_none());
    w.send("DIE").unwrap();
    let s = wait(&w, "death", |s| s.state == State::Failed);
    assert_eq!(s.error.as_deref(), Some("boom: out of luck"));
}

#[test]
fn every_answer_adds_its_tokens() {
    let r = rig("");
    let w = Worker::start(&r.spec, None).unwrap();
    for n in 1..=2 {
        w.send("hello").unwrap();
        let s = wait(&w, "the count", |s| s.state == State::Idle && s.tokens.read == 30 * n);
        assert_eq!((s.tokens.cached, s.tokens.written), (20 * n, 3 * n));
    }
}

#[test]
fn a_full_chatgpt_plan_says_where_to_look() {
    let r = rig("");
    let w = Worker::start(&r.spec, None).unwrap();
    w.send("SHARED").unwrap();
    let s = wait(&w, "the limit", |s| s.error.is_some());
    let e = s.error.unwrap();
    assert!(e.contains("Settings > Usage") && !e.contains("API key") && !e.contains("429"), "{e}");
}

#[test]
fn a_claude_sign_in_never_reaches_pi() {
    let login = [("HOME", "/h"), ("PATH", "/usr/bin"), ("ANTHROPIC_OAUTH_TOKEN", "t"), ("ANTHROPIC_AUTH_TOKEN", "t"), ("CLAUDE_CODE_OAUTH_TOKEN", "t"), ("PI_CODING_AGENT_DIR", "/theirs"), ("ANTHROPIC_API_KEY", "k")];
    let env = env_from(login.iter().map(|(k, v)| (k.to_string(), v.to_string())), "/opt/n/bin/node", Path::new("/muya/pi/agent"));
    let get = |k: &str| env.iter().filter(|(x, _)| x == k).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
    assert!(!env.iter().any(|(_, v)| v == "t"));
    assert_eq!(get("PI_CODING_AGENT_DIR"), ["/muya/pi/agent"]);
    assert_eq!((get("PATH"), get("ANTHROPIC_API_KEY"), get("HOME")), (vec!["/usr/bin:/opt/n/bin"], vec!["k"], vec!["/h"]));
}

#[test]
fn an_old_node_is_passed_over() {
    let d = tempfile::tempdir().unwrap();
    let dirs = ["old", "broken", "new"].map(|n| d.path().join(n));
    for (dir, text) in dirs.iter().zip(["echo v22.18.9", "exit 1", "echo v22.19.0"]) {
        std::fs::create_dir(dir).unwrap();
        script(&dir.join("node"), &format!("#!/bin/sh\n{text}\n"));
    }
    assert_eq!(node_in(dirs.iter().cloned()), Some(dirs[2].join("node").to_string_lossy().into_owned()));
    assert_eq!(node_in(dirs[..2].iter().cloned()), None);
}

#[test]
fn the_config_is_private_and_signed_in_needs_an_account() {
    let d = tempfile::tempdir().unwrap();
    let home = PiHome::new(&d.path().join("pi"));
    assert!(!home.installed() && !home.signed_in() && home.command().is_err());
    home.write_config().unwrap();
    let mode = |p: &str| std::fs::metadata(d.path().join(p)).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode("pi"), mode("pi/agent"), mode("pi/gate.js")), (0o700, 0o700, 0o600));
    let auth = d.path().join("pi/agent/auth.json");
    for (text, on) in [(r#"{"openai":{"type":"api_key"}}"#, false), (r#"{"anthropic":{"type":"oauth"}}"#, false), ("nonsense", false), (r#"{"openai":{"type":"oauth"}}"#, true)] {
        std::fs::write(&auth, text).unwrap();
        assert_eq!(home.signed_in(), on, "{text}");
    }
}

#[test]
fn links_and_reasons_are_read_from_output() {
    assert_eq!(link("Open this URL to sign in:\r\n  https://auth.example.com/a?b=c"), None, "the line is not complete yet");
    assert_eq!(link("Open:\r\n  https://auth.example.com/a?b=c\r\nmore").as_deref(), Some("https://auth.example.com/a?b=c"));
    assert_eq!(reason("npm error code ENOTFOUND\nnpm error network down\nnpm error A complete log of this run\n\n"), "npm error network down");
    assert_eq!(reason(""), "no reason was given.");
}

/// The real Pi with a model server on this Mac: MUYA_TEST_PI = the folder of an installed Pi, MUYA_TEST_AI = the server's port.
#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_asks_and_remembers() {
    let (pi, port) = (std::env::var("MUYA_TEST_PI").unwrap(), std::env::var("MUYA_TEST_AI").unwrap());
    let d = tempfile::tempdir().unwrap();
    let (home, project) = (d.path().join("pi"), d.path().join("project"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(home.join("agent")).unwrap();
    std::fs::write(project.join("a.txt"), "inside").unwrap();
    std::fs::write(d.path().join("out.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(d.path().join("out.txt"), project.join("link.txt")).unwrap();
    let models = json!({"providers": {"fake": {"baseUrl": format!("http://127.0.0.1:{port}/v1"), "api": "openai-completions", "apiKey": "x", "models": [{"id": "m1"}]}}});
    std::fs::write(home.join("agent/models.json"), models.to_string()).unwrap();
    std::os::unix::fs::symlink(&pi, home.join(format!("app-{}", muya_core::background::pi_setup::VERSION))).unwrap();
    let mut spec = Spec::for_user(PiHome::new(&home), &Wanted { cwd: project.to_string_lossy().into_owned(), model: "fake/m1".into(), permission: Permission::Ask, ..Default::default() }).unwrap();
    spec.env.retain(|(k, _)| k != "HOME");
    spec.env.push(("HOME".into(), d.path().to_string_lossy().into_owned()));

    // On its own: nothing is asked, and nothing gets out of the folder.
    spec.permission = Permission::Auto;
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let w = Worker::start(&spec, None).unwrap();
    for (task, ok) in [
        (r#"TOOL write {"path":"new.txt","content":"it's new"}"#, "Successfully"),
        (r#"TOOL bash {"command":"cat new.txt; echo \"$(pwd | xargs basename) ${MUYA_SANDBOX:-none}\"; touch $TMPDIR/t && echo tmp"}"#, "tool said: it's newproject none\ntmp\n"),
        (r#"TOOL edit {"path":"new.txt","edits":[{"oldText":"new","newText":"old"}]}"#, "Successfully"),
        (r#"TOOL write {"path":"../w.txt","content":"x"}"#, "Only files in the task's folder"),
        (r#"TOOL write {"path":"link.txt","content":"x"}"#, "Only files in the task's folder"),
        (r#"TOOL write {"path":".git/hooks/pre-commit","content":"x"}"#, "Files of git itself"),
        (r#"TOOL read {"path":"../out.txt"}"#, "reads only inside"),
        (r#"TOOL bash {"command":"echo x > ../w.txt"}"#, "not permitted"),
        (r#"TOOL bash {"command":"cat \"$PI_CODING_AGENT_DIR/models.json\""}"#, "not permitted"),
        (r#"TOOL bash {"command":"'; echo x > ../w.txt; '"}"#, "tool said:"),
    ] {
        w.send(task).unwrap();
        let s = wait(&w, task, |s| s.state != State::Working && s.unread == 0 && s.last_reply.starts_with("tool said:"));
        assert!(s.state == State::Idle && s.last_reply.contains(ok), "{task}: {s:?}");
        w.send("next").unwrap();
        wait(&w, "next", |s| s.state == State::Idle && s.last_reply.starts_with("next"));
    }
    assert!(!d.path().join("w.txt").exists() && std::fs::read_to_string(d.path().join("out.txt")).unwrap() == "outside");
    assert_eq!(std::fs::read_to_string(project.join("new.txt")).unwrap(), "it's old");
    // What the sandbox stops can still be done, with a question.
    for (allow, text) in [(false, "tool said: The operator refused this."), (true, "tool said: through\n")] {
        w.send(r#"TOOL bash_outside {"command":"echo x > ../through.txt && echo through"}"#).unwrap();
        let s = wait(&w, "the question", |s| s.state == State::Waiting);
        assert!(s.asks[0].tool == "bash_outside" && !d.path().join("through.txt").exists());
        w.answer(&s.asks[0].id, allow).unwrap();
        reply(&w, text);
    }
    w.close();
    wait(&w, "closed", |s| s.state == State::Closed);
    drop(w);

    spec.permission = Permission::Ask;
    let w = Worker::start(&spec, None).unwrap();
    w.send(r#"TOOL read {"path":"a.txt"}"#).unwrap();
    reply(&w, "tool said: inside");
    for (task, allow, text) in [
        (r#"TOOL read {"path":"link.txt"}"#, false, "tool said: The operator refused this."),
        (r#"TOOL read {"path":"../out.txt"}"#, true, "tool said: outside"),
        (r#"TOOL bash {"command":"touch no"}"#, false, "tool said: The operator refused this."),
        (r#"TOOL bash {"command":"touch yes && echo made"}"#, true, "tool said: made\n"),
    ] {
        w.send(task).unwrap();
        let s = wait(&w, task, |s| s.state == State::Waiting);
        w.answer(&s.asks[0].id, allow).unwrap();
        reply(&w, text);
    }
    assert!(project.join("yes").exists() && !project.join("no").exists());
    w.send(r#"TOOL write {"path":"w.txt","content":"x"}"#).unwrap();
    wait(&w, "write", |s| s.state == State::Waiting && s.asks[0].tool == "write");
    w.stop().unwrap();
    wait(&w, "stopped", |s| s.state == State::Idle);
    assert!(!project.join("w.txt").exists());
    let id = w.snapshot().session_id;
    w.close();
    wait(&w, "closed", |s| s.state == State::Closed);
    drop(w);

    // A role that only reads, even with bypass.
    (spec.permission, spec.files, spec.thinking) = (Permission::Bypass, Files::Read, "high".into());
    let closed = Worker::start(&spec, None).unwrap();
    closed.send("which").unwrap();
    let s = wait(&closed, "the tools", |s| s.state == State::Idle && s.last_reply.starts_with("which"));
    assert!(s.last_reply.contains("tools=bash,") && !["edit", "write", "bash_outside"].iter().any(|t| s.last_reply.split(['=', ',', ' ']).any(|x| x == *t)), "{}", s.last_reply);
    closed.send(r#"TOOL bash {"command":"cat a.txt; echo x > shut.txt || echo $(echo tmp > $TMPDIR/q && cat $TMPDIR/q)"}"#).unwrap();
    let s = wait(&closed, "the shell", |s| s.state == State::Idle && s.last_reply.starts_with("tool said:"));
    assert!(s.last_reply.contains("inside") && s.last_reply.contains("tmp") && !project.join("shut.txt").exists(), "{}", s.last_reply);
    drop(closed);
    spec.files = Files::Change;
    let free = Worker::start(&spec, None).unwrap();
    free.send(r#"TOOL bash {"command":"echo free > ../w.txt && echo written"}"#).unwrap();
    reply(&free, "tool said: written\n");
    drop(free);
    spec.permission = Permission::Ask;
    let w = Worker::start(&spec, Some(&id)).unwrap();
    w.send("again").unwrap();
    let s = wait(&w, "again", |s| s.state == State::Idle && s.last_reply.starts_with("again"));
    assert!(s.last_reply.contains("users=7"), "it forgot: {}", s.last_reply);
}

/// The real download from npm and the real sign-in page, up to the browser. MUYA_TEST_SETUP = an empty folder with `bin/open`, a
/// stand-in that writes its argument to `opened`; SHELL must put that `bin` first.
#[test]
#[ignore = "downloads Pi and asks OpenAI for a sign-in page"]
fn the_real_pi_installs_and_offers_the_sign_in_page() {
    let dir = std::path::PathBuf::from(std::env::var("MUYA_TEST_SETUP").unwrap());
    let home = PiHome::new(&dir.join("pi"));
    let setup = PiSetup::new(home.clone(), || {});
    let until = |what: &str, secs: u64, ok: &dyn Fn(&serde_json::Value) -> bool| {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let s = setup.status();
            if ok(&s) {
                return s;
            }
            assert!(Instant::now() < end, "{what}: {s}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    setup.install().unwrap();
    assert!(setup.install().is_err(), "one step at a time");
    let s = until("install", 100, &|s| s["busy"].is_null());
    assert!(s["installed"] == true && s["error"].is_null() && s["signedIn"] == false, "{s}");
    assert_eq!(setup.models().unwrap().iter().filter(|m| m["id"].as_str().unwrap().starts_with("openai/")).count(), 0, "nothing without a sign-in");
    setup.sign_in().unwrap();
    let s = until("the page", 30, &|s| s["link"].is_string() || s["busy"].is_null());
    let link = s["link"].as_str().unwrap_or_else(|| panic!("{s}")).to_string();
    let host = link.split('/').nth(2).unwrap_or_default();
    assert!(host.ends_with("openai.com") && link.contains("code_challenge"), "unexpected page on {host}");
    until("the browser", 5, &|_| std::fs::read_to_string(dir.join("opened")).is_ok_and(|o| o.trim() == link));
    setup.cancel();
    let s = until("cancel", 10, &|s| s["busy"].is_null());
    assert!(s["error"].is_null() && s["signedIn"] == false, "{s}");
}

/// AC10, first half: the operator finishes the sign-in in the browser. MUYA_TEST_SETUP = a folder with an installed Pi in `pi`.
#[test]
#[ignore = "opens the browser and waits for the operator"]
fn the_operator_signs_in_with_chatgpt() {
    let dir = std::path::PathBuf::from(std::env::var("MUYA_TEST_SETUP").unwrap());
    let setup = PiSetup::new(PiHome::new(&dir.join("pi")), || {});
    setup.sign_in().unwrap();
    while !setup.status()["busy"].is_null() {
        std::thread::sleep(Duration::from_millis(500));
    }
    let s = setup.status();
    assert!(s["signedIn"] == true && s["error"].is_null(), "{s}");
    let models = setup.models().unwrap();
    let ids: Vec<&str> = models.iter().filter_map(|m| m["id"].as_str()).collect();
    println!("models: {ids:?}");
    assert!(ids.iter().any(|m| m.starts_with("openai/")));
}
