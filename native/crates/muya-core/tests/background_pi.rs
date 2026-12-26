//! Background Pi worker against a fake `pi` that speaks its RPC protocol, and Pi's setup against a fake `node` and `npm`
//! (docs/prd-background-agents.md AC9). No login, no network. The tests with the real Pi are `#[ignore]`d. To run them, from `native/`
//! with the build environment of CLAUDE.md, and D = a new folder outside the repository:
//!
//! ```sh
//! cp crates/muya-core/src/background/pi/package*.json "$D" && npm ci --prefix "$D" --ignore-scripts --omit=dev
//! python3 -u crates/muya-core/tests/pi_model.py > "$D/port" & sleep 1
//! MUYA_TEST_PI="$D" MUYA_TEST_AI="$(cat "$D/port")" cargo test -p muya-core --test background_pi -- --ignored \
//!   the_real_pi_asks the_real_pi_does the_real_pi_keeps the_real_pi_starts; kill $!
//! ```
//! With a new HOME, SHELL=/bin/sh, a PATH without `node` and MUYA_TEST_NODE they run on a Node.js in Muya's own folder.
use muya_core::background::pi::{args, check_folder, Spec};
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
        access: None,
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
    for bin in ["pi/search/rg", "pi/search/fd"] {
        assert_eq!(mode(bin), 0o700);
        std::fs::set_permissions(d.path().join(bin), std::fs::Permissions::from_mode(0o600)).unwrap();
        home.write_config().unwrap();
        assert_eq!(mode(bin), 0o700, "a changed one is put right");
    }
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

/// The gate that `write_config` puts in place, run by the `node` on the PATH with an empty stand-in for Pi's library.
#[test]
fn a_search_needs_the_program_that_starts_it_in_the_sandbox() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("pi");
    let home = PiHome::new(&root);
    let lib = root.join("node_modules/@earendil-works/pi-coding-agent");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(root.join("package.json"), r#"{"type":"module"}"#).unwrap();
    std::fs::write(lib.join("package.json"), r#"{"type":"module","exports":"./index.js"}"#).unwrap();
    let tools = ["createBashTool", "createReadToolDefinition", "createEditToolDefinition", "createWriteToolDefinition", "createLsToolDefinition", "createGrepToolDefinition"];
    std::fs::write(lib.join("index.js"), tools.map(|t| format!("export const {t} = () => ({{}});\n")).concat()).unwrap();
    let ask = r#"
        const on = {};
        (await import(process.argv[1])).default({ registerTool() {}, on: (name, f) => (on[name] = f) });
        const said = [];
        for (const toolName of ["grep", "find", "read"]) said.push((await on.tool_call({ toolName, input: {} }, { cwd: process.cwd() }))?.reason ?? "yes");
        console.log(said.join("|"));
    "#;
    let answers = || {
        let o = std::process::Command::new("node")
            .args(["--input-type=module", "-e", ask])
            .arg(home.gate())
            .current_dir(d.path())
            .envs([("MUYA_PERMISSION", "auto"), ("MUYA_SANDBOX", "(version 1)")])
            .env("MUYA_SANDBOX_TMP", root.join("tmp"))
            .env("PI_CODING_AGENT_DIR", root.join("agent"))
            .output()
            .expect("node on the PATH");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    const NO: &str = "This tool is not available. Search with the shell.";
    home.write_config().unwrap();
    assert_eq!(answers(), "yes|yes|yes");
    for (bin, said) in [("rg", format!("{NO}|yes|yes")), ("fd", format!("yes|{NO}|yes"))] {
        let at = root.join("search").join(bin);
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(answers(), said, "{bin} cannot run");
        std::fs::remove_file(&at).unwrap();
        assert_eq!(answers(), said, "{bin} is missing");
        home.write_config().unwrap();
        // Pi's own copy would come first.
        std::fs::create_dir_all(root.join("agent/bin")).unwrap();
        std::fs::write(root.join("agent/bin").join(bin), "").unwrap();
        assert_eq!(answers(), said, "{bin} is there twice");
        std::fs::remove_file(root.join("agent/bin").join(bin)).unwrap();
    }
}

/// MUYA_TEST_NODE = an unpacked Node.js: a copy of it becomes Muya's own one, so with none in the PATH Pi runs on it.
fn bring_node(home: &Path) {
    let Ok(node) = std::env::var("MUYA_TEST_NODE") else { return };
    let to = home.join("node-v99.0.0");
    assert!(std::process::Command::new("/bin/cp").args(["-Rc", &node]).arg(&to).status().unwrap().success());
    assert_eq!(PiHome::new(home).command().unwrap()[0], to.join("bin/node").to_string_lossy(), "another Node.js was found first");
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
    bring_node(&home);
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

/// The real Pi in the sandbox, with a scripted model. `d` holds the agent's home, `d/project` its folder.
struct Boxed {
    d: tempfile::TempDir,
    spec: Spec,
}

fn boxed() -> Boxed {
    let (pi, port) = (std::env::var("MUYA_TEST_PI").unwrap(), std::env::var("MUYA_TEST_AI").unwrap());
    let d = tempfile::tempdir().unwrap();
    let (home, project) = (d.path().join("pi"), d.path().join("project"));
    for dir in ["pi/agent", "project/sub", "other", ".ssh", "bin"] {
        std::fs::create_dir_all(d.path().join(dir)).unwrap();
    }
    std::fs::write(d.path().join(".ssh/note"), "PRIVATE").unwrap();
    std::fs::write(d.path().join("other/note"), "outside").unwrap();
    std::fs::write(project.join("sub/note"), "inside").unwrap();
    let models = json!({"providers": {"fake": {"baseUrl": format!("http://127.0.0.1:{port}/v1"), "api": "openai-completions", "apiKey": "x", "models": [{"id": "m1", "input": ["text", "image"]}]}}});
    std::fs::write(home.join("agent/models.json"), models.to_string()).unwrap();
    std::os::unix::fs::symlink(&pi, home.join(format!("app-{}", muya_core::background::pi_setup::VERSION))).unwrap();
    bring_node(&home);
    let mut spec = Spec::for_user(PiHome::new(&home), &Wanted { cwd: project.to_string_lossy().into_owned(), model: "fake/m1".into(), permission: Permission::Auto, ..Default::default() }).unwrap();
    // A stand-in for `fd`, which few Macs have: it prints what is in the folder it is given last.
    script(&d.path().join("bin/fd"), "#!/bin/sh\nfor at; do :; done\nfor f in \"$at\"/*; do [ -f \"$f\" ] && echo \"$f:$(cat \"$f\")\"; done\nexit 0\n");
    let path = spec.env.iter().find(|(k, _)| k == "PATH").unwrap().1.clone();
    spec.env.retain(|(k, _)| k != "HOME" && k != "PATH");
    spec.env.push(("HOME".into(), d.path().to_string_lossy().into_owned()));
    spec.env.push(("PATH".into(), format!("{}:{path}", d.path().join("bin").display())));
    Boxed { d, spec }
}

/// Runs the calls as one batch and gives what the tools said.
fn batch(w: &Worker, calls: serde_json::Value) -> String {
    let task = format!("TOOLS {calls}");
    w.send(&task).unwrap();
    let s = wait(w, &task, |s| s.state == State::Idle && s.unread == 0 && s.last_reply.starts_with("tool said:"));
    w.send("next").unwrap();
    wait(w, "next", |s| s.state == State::Idle && s.last_reply.starts_with("next"));
    s.last_reply
}

/// Every file tool stays in the sandbox when its path changes between the check and the call.
#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_keeps_its_file_tools_in_the_sandbox_when_a_path_changes() {
    let r = boxed();
    let project = r.d.path().join("project");
    let w = Worker::start(&r.spec, None).unwrap();
    let list = |dir: &str| {
        let mut all: Vec<_> = std::fs::read_dir(r.d.path().join(dir)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    };
    for (to, tool, input) in [
        ("other", "write", json!({"path": "sub/note", "content": "changed"})),
        ("other", "write", json!({"path": "sub/new", "content": "changed"})),
        ("other", "write", json!({"path": "sub/deep/new", "content": "changed"})),
        ("other", "edit", json!({"path": "sub/note", "edits": [{"oldText": "side", "newText": "changed"}]})),
        (".ssh", "edit", json!({"path": "sub/note", "edits": [{"oldText": "PRIVATE", "newText": "changed"}]})),
        (".ssh", "read", json!({"path": "sub/note"})),
        (".ssh", "read", json!({"path": "sub/note", "limit": -1})),
        (".ssh", "ls", json!({"path": "sub"})),
        (".ssh", "grep", json!({"path": "sub", "pattern": "PRI"})),
        (".ssh", "find", json!({"path": "sub", "pattern": "*"})),
    ] {
        let what = format!("{tool} {input} with a link to {to}");
        let swap = format!("(until [ -e go ]; do sleep 0.02; done; mv sub was && ln -s ../{to} sub && touch swapped) >/dev/null 2>&1 &");
        assert!(batch(&w, json!([{"name": "bash", "input": {"command": swap}}])).starts_with("tool said:"));
        w.send(&format!("TOOLS {}", json!([{"name": tool, "input": input}, {"name": "bash_outside", "input": {"command": "true"}}]))).unwrap();
        let s = wait(&w, &what, |s| s.state == State::Waiting);
        std::fs::write(project.join("go"), "").unwrap();
        let end = Instant::now() + Duration::from_secs(8);
        while !project.join("swapped").exists() {
            assert!(Instant::now() < end, "{what}: not replaced");
            std::thread::sleep(Duration::from_millis(5));
        }
        w.answer(&s.asks[0].id, false).unwrap();
        let s = wait(&w, &what, |s| s.state == State::Idle && s.last_reply.starts_with("tool said:"));
        assert!(s.last_reply.contains("The operator refused this.") && !s.last_reply.contains("Only files") && !s.last_reply.contains("reads only"), "{what}: the check had passed: {}", s.last_reply);
        assert!(!s.last_reply.contains("PRIVATE") && !s.last_reply.contains("Successfully"), "{what}: {}", s.last_reply);
        if tool == "ls" {
            assert!(!s.last_reply.contains("note"), "{what}: {}", s.last_reply);
        }
        assert_eq!((list("other"), list(".ssh")), (vec!["note".to_string()], vec!["note".to_string()]), "{what}");
        assert_eq!(std::fs::read_to_string(r.d.path().join("other/note")).unwrap(), "outside", "{what}");
        assert_eq!(std::fs::read_to_string(r.d.path().join(".ssh/note")).unwrap(), "PRIVATE", "{what}");
        w.send("next").unwrap();
        wait(&w, "next", |s| s.state == State::Idle && s.last_reply.starts_with("next"));
        for f in ["go", "swapped", "sub"] {
            std::fs::remove_file(project.join(f)).unwrap();
        }
        std::fs::rename(project.join("was"), project.join("sub")).unwrap();
    }
}

/// Also with the spellings of a name that Pi tries by itself.
#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_keeps_other_spellings_in_the_sandbox() {
    let r = boxed();
    let project = r.d.path().join("project");
    std::os::unix::fs::symlink(r.d.path().join(".ssh/note"), project.join("it\u{2019}s")).unwrap();
    std::os::unix::fs::symlink(r.d.path().join("other/note"), project.join("that\u{2019}s")).unwrap();
    let w = Worker::start(&r.spec, None).unwrap();
    let t = batch(&w, json!([{"name": "read", "input": {"path": "it's"}}, {"name": "edit", "input": {"path": "that's", "edits": [{"oldText": "outside", "newText": "changed"}]}}]));
    assert!(!t.contains("PRIVATE") && !t.contains("Successfully"), "{t}");
    assert_eq!(std::fs::read_to_string(r.d.path().join("other/note")).unwrap(), "outside");
}

/// `rg` and `fd` are started by Pi itself, not through its operations. The stand-ins try to read what the sandbox closes.
#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_starts_its_searches_in_the_sandbox() {
    let r = boxed();
    script(&r.d.path().join("bin/fd"), "#!/bin/sh\necho \"/fd:$(cat \"$HOME/other/note\" \"$HOME/.ssh/note\" 2>&1)\"\n");
    script(&r.d.path().join("bin/rg"), "#!/bin/sh\necho '{\"type\":\"match\",\"data\":{\"path\":{\"text\":\"rg\"},\"line_number\":1,\"lines\":{\"text\":\"'$(cat \"$HOME/other/note\" \"$HOME/.ssh/note\" 2>&1)'\"}}}'\n");
    let w = Worker::start(&r.spec, None).unwrap();
    for (tool, bin) in [("grep", "rg"), ("find", "fd")] {
        let t = batch(&w, json!([{"name": tool, "input": {"pattern": "x"}}]));
        assert!(t.contains(bin) && t.contains("outside") && t.contains("not permitted") && !t.contains("PRIVATE"), "{tool}: {t}");
    }
    // Without the program in front there is no search, rather than one outside the sandbox.
    for (tool, bin) in [("grep", "rg"), ("find", "fd")] {
        let at = r.d.path().join("pi/search").join(bin);
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
        let t = batch(&w, json!([{"name": tool, "input": {"pattern": "x"}}]));
        assert_eq!(t, "tool said: This tool is not available. Search with the shell.", "{tool}");
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // The same with a copy in Pi's own folder, which would come first.
    std::fs::create_dir(r.d.path().join("pi/agent/bin")).unwrap();
    for (tool, bin) in [("grep", "rg"), ("find", "fd")] {
        std::fs::copy(r.d.path().join("bin").join(bin), r.d.path().join("pi/agent/bin").join(bin)).unwrap();
        let t = batch(&w, json!([{"name": tool, "input": {"pattern": "x"}}]));
        assert_eq!(t, "tool said: This tool is not available. Search with the shell.", "{tool}");
    }
}

#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_does_ordinary_file_work_in_the_sandbox() {
    let mut r = boxed();
    let project = r.d.path().join("project");
    let at = |p: &str| project.join(p);
    let w = Worker::start(&r.spec, None).unwrap();
    let one = |tool: &str, input: serde_json::Value| batch(&w, json!([{"name": tool, "input": input}]));
    let same = |a: &Path, b: &[u8]| assert!(std::fs::read(a).unwrap() == b, "{}", a.display());

    // New files in new folders, names that a shell would take apart, an existing file with its mode.
    let odd = "a b/$(touch x)/-n 'q' \"d\" \u{e7}\n*.txt";
    assert!(one("write", json!({"path": odd, "content": "it's $HOME `x`\n"})).contains("Successfully"));
    same(&at(odd), b"it's $HOME `x`\n");
    assert_eq!(one("read", json!({"path": odd})), "tool said: it's $HOME `x`\n");
    std::fs::write(at("run.sh"), "old and longer").unwrap();
    std::fs::set_permissions(at("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(one("write", json!({"path": "run.sh", "content": ""})).contains("Successfully"));
    same(&at("run.sh"), b"");
    assert_eq!(std::fs::metadata(at("run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(one("read", json!({"path": "run.sh"})), "tool said: (no tool output)");

    // Large: 8 MB through write, edit and read.
    let line = "0123456789abcdef\n";
    let big = line.repeat(8 * 1024 * 1024 / line.len());
    std::fs::write(at("big.txt"), format!("{big}LAST")).unwrap();
    assert!(one("edit", json!({"path": "big.txt", "edits": [{"oldText": "LAST", "newText": "DONE"}]})).contains("Successfully"));
    same(&at("big.txt"), format!("{big}DONE").as_bytes());
    let lines = big.lines().count() + 1;
    assert_eq!(one("read", json!({"path": "big.txt", "offset": lines})), "tool said: DONE");
    assert!(one("read", json!({"path": "big.txt"})).contains(&format!("of {lines}")));
    let n = 3 * 1024 * 1024;
    assert!(batch(&w, json!([{"name": "write", "input": {"path": "wide.txt", "content": "x"}, "times": n}])).contains("Successfully"));
    same(&at("wide.txt"), "x".repeat(n).as_bytes());

    // Bytes that are no text, line ends, a byte order mark: as Pi itself treats them.
    std::fs::write(at("latin.txt"), b"caf\xe9 one\n").unwrap();
    assert_eq!(one("read", json!({"path": "latin.txt"})), "tool said: caf\u{fffd} one\n");
    std::fs::write(at("crlf.txt"), b"\xef\xbb\xbfone\r\ntwo\r\n").unwrap();
    assert!(one("edit", json!({"path": "crlf.txt", "edits": [{"oldText": "two", "newText": "2"}]})).contains("Successfully"));
    same(&at("crlf.txt"), b"\xef\xbb\xbfone\r\n2\r\n");
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\0\x05\0\x01\xff\x89\x99=\x1d\0\0\0\0IEND\xaeB`\x82";
    std::fs::write(at("dot"), png).unwrap();
    assert!(one("read", json!({"path": "dot"})).contains("Read image file dot [image/png]"));
    same(&at("dot"), png);

    // Links that stay inside, to a file and to a folder.
    std::fs::write(at("sub/deep"), "deep").unwrap();
    std::os::unix::fs::symlink("sub/deep", at("to-file")).unwrap();
    std::os::unix::fs::symlink("sub", at("to-folder")).unwrap();
    assert_eq!(one("read", json!({"path": "to-file"})), "tool said: deep");
    assert!(one("write", json!({"path": "to-file", "content": "through"})).contains("Successfully"));
    assert!(one("edit", json!({"path": "to-folder/deep", "edits": [{"oldText": "through", "newText": "both"}]})).contains("Successfully"));
    assert!(at("to-file").is_symlink() && at("to-folder").is_symlink());
    same(&at("sub/deep"), b"both");
    assert!(one("write", json!({"path": "to-folder/n/new", "content": "n"})).contains("Successfully"));
    same(&at("sub/n/new"), b"n");

    // Lists, searches and what they say when there is nothing.
    std::os::unix::fs::symlink("nowhere", at("sub/broken")).unwrap();
    std::fs::write(at("sub/.hidden"), "").unwrap();
    assert_eq!(one("ls", json!({"path": "to-folder"})), "tool said: .hidden\ndeep\nn/\nnote");
    std::fs::create_dir(at("empty")).unwrap();
    assert_eq!(one("ls", json!({"path": "empty"})), "tool said: (empty directory)");
    assert!(one("ls", json!({"path": "missing"})).contains("Path not found"));
    assert!(one("ls", json!({"path": "sub/note"})).contains("Not a directory"));
    assert!(one("read", json!({"path": "missing"})).contains("ENOENT"));
    assert!(one("read", json!({"path": "sub"})).contains("EISDIR"));
    assert!(one("edit", json!({"path": "missing", "edits": [{"oldText": "a", "newText": "b"}]})).contains("Error code: ENOENT"));
    assert_eq!(one("grep", json!({"path": "sub", "pattern": "ins"})), "tool said: note:1: inside");
    assert_eq!(one("grep", json!({"path": "sub/note", "pattern": "ins"})), "tool said: note:1: inside");
    assert!(one("grep", json!({"path": "missing", "pattern": "a"})).contains("Path not found"));
    assert_eq!(one("find", json!({"path": "sub", "pattern": "note"})), "tool said: deep:both\nnote:inside");
    // The shell finds the real programs, not Muya's stand-ins.
    let t = one("bash", json!({"command": "command -v rg fd"}));
    assert!(t.contains("/bin/fd") && !t.contains("/pi/search"), "{t}");
    // Two changes of one file in one batch keep their order.
    let t = batch(&w, json!([{"name": "write", "input": {"path": "order", "content": "one"}}, {"name": "edit", "input": {"path": "order", "edits": [{"oldText": "one", "newText": "two"}]}}]));
    assert_eq!(t.matches("Successfully").count(), 2, "{t}");
    same(&at("order"), b"two");
    let left: Vec<_> = std::fs::read_dir(r.d.path().join("pi")).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n.to_string_lossy().starts_with("look-")).collect();
    assert!(left.is_empty(), "{left:?}");
    drop(w);

    // A role that only reads has no tool that writes, and still reads.
    r.spec.files = Files::Read;
    let w = Worker::start(&r.spec, None).unwrap();
    let t = batch(&w, json!([{"name": "write", "input": {"path": "no", "content": "x"}}, {"name": "edit", "input": {"path": "order", "edits": [{"oldText": "two", "newText": "x"}]}}, {"name": "read", "input": {"path": "order"}}]));
    assert!(t.matches("not found").count() == 2 && t.ends_with("| two"), "{t}");
    assert!(!at("no").exists());
    same(&at("order"), b"two");
}

#[test]
fn a_folder_inside_a_secret_one_is_refused_only_for_the_sandbox() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("Library/Application Support/app");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(home.path().join("project")).unwrap();
    let check = |cwd: &Path, permission, files| check_folder(home.path(), &Wanted { cwd: cwd.to_string_lossy().into_owned(), permission, files, ..Default::default() });
    for (permission, files) in [(Permission::Auto, Files::Change), (Permission::Auto, Files::Check), (Permission::Auto, Files::Read), (Permission::Bypass, Files::Read)] {
        assert!(check(&cwd, permission, files).unwrap_err().contains("sandbox closes"), "{permission:?} {files:?}");
        check(&home.path().join("project"), permission, files).unwrap();
    }
    check(&cwd, Permission::Ask, Files::Change).unwrap();
    check(&cwd, Permission::Bypass, Files::Change).unwrap();
    // As before: a folder that holds sign-ins is refused unless nothing is checked at all.
    assert!(check(home.path(), Permission::Ask, Files::Change).is_err() && check(home.path(), Permission::Bypass, Files::Change).is_ok());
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
