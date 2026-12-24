//! PRD update-keeps-sessions P2.2 / P2.5 on a real ptyd: the daemon-side restore (state machine, parallelism bound,
//! D19 suspension, cause, opt-out, idempotency) and the replay of stored output (AC15-AC22, AC25, AC47, AC48b,
//! AC60, AC61, AC63 at daemon level).

mod common;

use common::*;
use muya_proto::{Control, Decoder, Frame, Role, SessionInfo};
use muyad::registry::State;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const SH: &str = "/bin/sh";

fn uuid(tag: u16, n: u16) -> String {
    format!("{tag:08x}-0000-4000-8000-{n:012x}")
}

/// A fake `claude` on the login shell's PATH (through the rc files, as for a real one): logs its argv, then echoes
/// typed bytes visibly (`cat -v`), so a terminal reply written into the new program would show on screen.
fn fake_claude() -> PathBuf {
    static LOG: OnceLock<PathBuf> = OnceLock::new();
    LOG.get_or_init(|| {
        fake_home();
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        std::fs::create_dir_all(home.join("bin")).unwrap();
        let bin = home.join("bin/claude");
        std::fs::write(&bin, "#!/bin/sh\ncase \"$1\" in agents) echo '[]'; exit;; --version) echo '999.0.0 (Claude Code)'; exit;; esac\necho \"$*\" >> \"$HOME/claude-argv.log\"\nexec cat -v\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.join(".zshrc"), "export PATH=\"$HOME/bin:$PATH\"\n").unwrap();
        home.join("claude-argv.log")
    })
    .clone()
}

fn login_is_zsh() -> bool {
    let shell = unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_shell.is_null() { String::new() } else { std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned() }
    };
    shell.ends_with("/zsh")
}

/// Lines of the fake claude's argv log that name `conv`.
fn resumed(conv: &str) -> usize {
    std::fs::read_to_string(fake_claude()).unwrap_or_default().lines().filter(|l| l.split_whitespace().any(|w| w == conv)).count()
}

/// The production order of `main.rs`: state dir, hooks, persistence, then the first link.
fn muyad_on(b: &Bundle, hooks: muyad::TestHooks) -> Arc<muyad::Muyad> {
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    m.set_sibling_ptyd(&b.new);
    m.set_claude_ids(|_| Default::default());
    m.set_on_link_lost(|_| {});
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    m.set_test_hooks(hooks);
    m.set_prefs_path(&b.dir.join("prefs.json"));
    m.start_persistence();
    wait_until("muyad links", Duration::from_secs(10), || m.ensure_link().is_ok());
    m
}

fn entry(u: &str, cwd: &str, kind: &str, conv: Option<(&str, Option<&str>)>) -> Value {
    let mut e = json!({ "uuid": u, "cwd": cwd, "kind": kind, "state": "live" });
    if let Some((id, mode)) = conv {
        e["agent_session_id"] = id.into();
        let mut argv = vec!["claude".to_string(), "--resume".into(), id.into()];
        match mode {
            Some("bypass") => argv.push("--dangerously-skip-permissions".into()),
            Some(m) => argv.extend(["--permission-mode".to_string(), m.to_string()]),
            None => {}
        }
        if let Some(m) = mode {
            e["permission_mode"] = m.into();
        }
        e["resume_argv"] = json!(argv);
    }
    e
}

fn seed(b: &Bundle, entries: Vec<Value>) {
    let doc = json!({ "schema": 1, "sessions": entries });
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), doc.to_string()).unwrap();
}

/// Seeds entries whose resume facts carry the MAC `sessions.annotate` would have written, under the daemon's own key
/// source (dev builds: the state-dir file). Unsigned [`seed`] entries are what a planted file looks like.
fn seed_signed(b: &Bundle, mut entries: Vec<Value>) {
    let src = muya_core::scrollback::select_key_source(None, true, false, &b.state, "unused");
    let hub = muyad::scrollback_host::Hub::start(&b.state, src);
    assert_eq!(hub.wait_key(Duration::from_secs(5)), muyad::scrollback_host::KeyState::Ready);
    for e in entries.iter_mut() {
        let parsed: muyad::registry::Entry = serde_json::from_value(e.clone()).unwrap();
        let (id, tag) = hub.facts_mac(&muyad::registry::resume_facts(&parsed)).unwrap();
        e["facts_mac"] = muyad::registry::format_mac(id, &tag).into();
    }
    seed(b, entries);
}

fn shells(b: &Bundle, tag: u16, n: u16) -> Vec<String> {
    let ids: Vec<String> = (1..=n).map(|i| uuid(tag, i)).collect();
    seed(b, ids.iter().map(|u| entry(u, &b.work(), "shell", None)).collect());
    ids
}

fn status(app: &mut App) -> Value {
    app.rpc("restore.status", "{}").unwrap()
}

fn wait_restored(app: &mut App, total: u64, within: Duration) -> Value {
    let end = Instant::now() + within;
    loop {
        let st = status(app);
        if st["pending"] == 0 && st["done"] == total && st["running"] == false {
            return st;
        }
        assert!(Instant::now() < end, "restore did not finish: {st}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn live_uuids(m: &muyad::Muyad) -> Vec<String> {
    m.sessions().into_iter().filter(|s| s.exited.is_none()).filter_map(|s| s.uuid).collect()
}

fn registry_uuids(m: &muyad::Muyad) -> Vec<String> {
    m.registry().unwrap().entries().into_iter().map(|e| e.uuid).collect()
}

fn no_duplicates(v: &[String]) -> bool {
    let set: std::collections::HashSet<&String> = v.iter().collect();
    set.len() == v.len()
}

fn hooks() -> muyad::TestHooks {
    muyad::TestHooks::default()
}

/// AC15 / AC17 / AC20 / AC22 (daemon half): after a ptyd crash every entry comes back exactly once with its UUID,
/// two shells of one folder stay two, each conversation is resumed once with its own mode flag, the stored output is
/// above the new program, the cause is `ptyd_lost`, nothing failed, and a second `restore.begin` spawns nothing.
#[test]
fn restore_after_ptyd_crash_brings_each_session_back_once() {
    if !login_is_zsh() {
        return eprintln!("skipped: the login shell is not zsh (the fake claude is put on PATH through .zshrc)");
    }
    fake_claude();
    let b = Bundle::new("rs-crash");
    let p1 = Ptyd::start(&b.new, &b.sock, &[]);
    let m1 = muyad_on(&b, hooks());
    let hub = m1.scrollback_hub().unwrap();
    hub.wait_key(Duration::from_secs(5));
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    let (a, _) = app.spawn(&[SH, "-c", "printf 'MAR%sKA\\n' X; sleep 600"], &b.work());
    let (s2, _) = app.spawn(&[SH, "-c", "sleep 600"], &b.work());
    let (c1, _) = app.spawn(&[SH, "-c", "sleep 600"], &b.work());
    let (c2, _) = app.spawn(&[SH, "-c", "sleep 600"], &b.work());
    let u = |id| m1.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
    let (ua, us2, uc1, uc2) = (u(a), u(s2), u(c1), u(c2));
    for (uu, conv, mode, flag) in [(&uc1, "rs-crash-c1", "plan", vec!["--permission-mode", "plan"]), (&uc2, "rs-crash-c2", "bypass", vec!["--dangerously-skip-permissions"])] {
        let mut argv = vec!["claude", "--resume", conv];
        argv.extend(flag);
        let p = json!({ "uuid": uu, "kind": "claude", "agent_session_id": conv, "permission_mode": mode, "resume_argv": argv });
        app.rpc("sessions.annotate", &p.to_string()).unwrap();
    }
    wait_until("marker stored", Duration::from_secs(15), || hub.read(&ua).is_some_and(|r| String::from_utf8_lossy(&r.stream()).contains("MARXKA")));
    drop(app);
    unsafe { libc::kill(p1.pid(), libc::SIGKILL) };
    drop(p1);
    drop(m1);

    let _p2 = Ptyd::start(&b.new, &b.sock, &[]);
    let m2 = muyad_on(&b, hooks());
    let mut app = App::connect(&m2, muya_proto::PROTO_MINOR);
    let st = status(&mut app);
    assert_eq!((st["pending"].clone(), st["total"].clone(), st["cause"].clone()), (4.into(), 4.into(), "ptyd_lost".into()), "{st}");
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], true);
    let st = wait_restored(&mut app, 4, Duration::from_secs(30));
    assert_eq!(st["failed"], json!([]), "{st}");
    assert_eq!(st["spawn_attempts"], 4, "{st}");
    let mut live = live_uuids(&m2);
    live.sort();
    let mut want = vec![ua.clone(), us2, uc1, uc2];
    want.sort();
    assert_eq!(live, want, "same-folder shells both restored, each uuid once");
    assert!(no_duplicates(&registry_uuids(&m2)));
    wait_until("each conversation resumed once", Duration::from_secs(15), || resumed("rs-crash-c1") == 1 && resumed("rs-crash-c2") == 1);
    let log = std::fs::read_to_string(fake_claude()).unwrap();
    assert!(log.lines().any(|l| l == "--resume rs-crash-c1 --permission-mode plan"), "{log}");
    assert!(log.lines().any(|l| l == "--resume rs-crash-c2 --dangerously-skip-permissions"), "{log}");
    let id = m2.sessions().into_iter().find(|s| s.uuid.as_deref() == Some(ua.as_str())).unwrap().id;
    let t = text(&m2, id);
    let (mark, line) = (t.find("MARXKA"), t.find("\u{2014} restored \u{2014}"));
    assert!(mark.is_some() && line.is_some() && mark < line, "stored output above the restored line: {t:?}");
    // Idempotent: nothing is pending, so a second call spawns nothing.
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], false);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(status(&mut app)["spawn_attempts"], 4);
    assert_eq!(resumed("rs-crash-c1"), 1);
}

/// AC57 / P2.5: stored output holding device-attribute and status queries is replayed under the reply gate before the
/// program starts: the new program (a `cat -v`) sees none of the answers.
#[test]
fn restore_replays_stored_output_before_the_program_and_answers_nothing() {
    if !login_is_zsh() {
        return eprintln!("skipped: the login shell is not zsh");
    }
    fake_claude();
    let b = Bundle::new("rs-gate");
    let u = uuid(0x6a7e, 1);
    seed_signed(&b, vec![entry(&u, &b.work(), "claude", Some(("rs-gate-c", None)))]);
    write_stored(&b, &u, 0, b"\x1bcOLD-PROMPT$ \x1b[c\x1b[5n\x1b[6n\x1b[>c\r\n", b"OLD-TAIL\r\n");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    app.rpc("restore.begin", "{}").unwrap();
    wait_restored(&mut app, 1, Duration::from_secs(20));
    wait_until("the program started", Duration::from_secs(15), || resumed("rs-gate-c") == 1);
    let id = m.sessions().into_iter().find(|s| s.uuid.as_deref() == Some(u.as_str())).unwrap().id;
    std::thread::sleep(Duration::from_millis(800));
    let t = text(&m, id);
    let (old, line) = (t.find("OLD-TAIL"), t.find("\u{2014} restored \u{2014}"));
    assert!(old.is_some() && old < line, "{t:?}");
    assert!(!t.contains("^["), "a reply to a replayed query reached the new program: {t:?}");
}

/// M2: resume facts the daemon did not sign never run the agent. A planted bypass entry (no MAC), a signed `plan` entry
/// edited to bypass, and a valid MAC moved onto another entry all come back as plain shells, reported `argv_refused`.
#[test]
fn restore_planted_or_edited_resume_facts_restore_a_shell() {
    if !login_is_zsh() {
        return eprintln!("skipped: the login shell is not zsh (the fake claude is put on PATH through .zshrc)");
    }
    fake_claude();
    let b = Bundle::new("rs-mac");
    let (planted, edited, moved, honest) = (uuid(0x3ac, 1), uuid(0x3ac, 2), uuid(0x3ac, 3), uuid(0x3ac, 4));
    seed_signed(&b, vec![
        entry(&edited, &b.work(), "claude", Some(("rs-mac-edit", Some("plan")))),
        entry(&honest, &b.work(), "claude", Some(("rs-mac-ok", Some("bypass")))),
    ]);
    let path = b.state.join(muyad::registry::REGISTRY_FILE);
    let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let signed = doc["sessions"].as_array().unwrap().clone();
    let mut tampered = signed[0].clone();
    tampered["permission_mode"] = "bypass".into();
    tampered["resume_argv"] = json!(["claude", "--resume", "rs-mac-edit", "--dangerously-skip-permissions"]);
    let mut stolen = entry(&moved, &b.work(), "claude", Some(("rs-mac-ok", Some("bypass"))));
    stolen["agent_session_id"] = "rs-mac-moved".into();
    stolen["resume_argv"] = json!(["claude", "--resume", "rs-mac-moved", "--dangerously-skip-permissions"]);
    stolen["facts_mac"] = signed[1]["facts_mac"].clone();
    doc["sessions"] = json!([entry(&planted, &b.work(), "claude", Some(("rs-mac-plant", Some("bypass")))), tampered, stolen, signed[1].clone()]);
    std::fs::write(&path, doc.to_string()).unwrap();

    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], true);
    let end = Instant::now() + Duration::from_secs(30);
    let st = loop {
        let st = status(&mut app);
        if st["pending"] == 0 && st["running"] == false {
            break st;
        }
        assert!(Instant::now() < end, "restore did not finish: {st}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut failed: Vec<(String, String)> = st["failed"].as_array().unwrap().iter().map(|f| (f["uuid"].as_str().unwrap().to_owned(), f["reason"].as_str().unwrap().to_owned())).collect();
    failed.sort();
    let mut want: Vec<(String, String)> = [&planted, &edited, &moved].iter().map(|u| (u.to_string(), "argv_refused".to_string())).collect();
    want.sort();
    assert_eq!(failed, want, "{st}");
    assert_eq!(st["done"], 1, "{st}");
    let mut live = live_uuids(&m);
    live.sort();
    let mut all = vec![planted, edited, moved, honest];
    all.sort();
    assert_eq!(live, all, "each comes back, the unauthenticated ones as shells");
    // The app signs again what it reads here, so only facts that verify carry a mode.
    let wire = m.registry_wire();
    let modes: Vec<(&str, Option<&str>)> = wire["sessions"].as_array().unwrap().iter().filter(|s| s["verified"] == true || !s["permission_mode"].is_null()).map(|s| (s["agent_session_id"].as_str().unwrap(), s["permission_mode"].as_str())).collect();
    assert_eq!(modes, vec![("rs-mac-ok", Some("bypass"))], "{wire}");
    wait_until("the signed conversation resumed", Duration::from_secs(15), || resumed("rs-mac-ok") == 1);
    std::thread::sleep(Duration::from_millis(800));
    for conv in ["rs-mac-plant", "rs-mac-edit", "rs-mac-moved"] {
        assert_eq!(resumed(conv), 0, "{conv} ran the agent from unauthenticated facts");
    }
}

/// M3: the restore and registry methods answer only the operator's connection. A connection whose verified peer is
/// not the app (`caller_for` -> `Agent`) is refused even though its `Hello` claims the App role.
#[test]
fn restore_rpcs_answer_only_an_operator_connection() {
    let b = Bundle::new("rs-caller");
    let ids = shells(&b, 0xca, 1);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    let mut agent = App::connect_as(&m, muya_proto::PROTO_MINOR, muyad::rpc_bridge::Caller::Agent);
    let calls = [
        ("sessions.annotate", json!({ "uuid": ids[0], "kind": "claude", "agent_session_id": "x1", "permission_mode": "bypass", "resume_argv": ["claude", "--resume", "x1", "--dangerously-skip-permissions"] })),
        ("sessions.close", json!({ "uuid": ids[0] })),
        ("sessions.registry", json!({})),
        ("restore.begin", json!({})),
        ("restore.now", json!({})),
        ("restore.status", json!({})),
    ];
    for (method, p) in &calls {
        let e = agent.rpc(method, &p.to_string()).unwrap_err();
        assert!(e.starts_with("BadRequest:") && e.contains("app-only"), "{method}: {e}");
    }
    let e = agent.rpc("vault.reveal", "{}").unwrap_err();
    assert!(e.contains("operator-only"), "{e}");
    let kept = m.registry().unwrap().get(&ids[0]).expect("not closed");
    assert_eq!((kept.kind, kept.state), (muyad::registry::Kind::Shell, State::PendingRestore), "not annotated, not restored");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.status", "{}").unwrap()["pending"], 1);
    assert_eq!(app.rpc("sessions.registry", "{}").unwrap()["sessions"][0]["uuid"], ids[0].as_str());
}

/// The verified identity, never the self-declared role, picks the caller class. The `Peer`s are shaped as
/// `muya_peer::verify` builds them (`muya-peer/src/lib.rs`: DevSameUser without, Signed with the matched identifier).
#[test]
fn restore_caller_class_follows_the_verified_peer() {
    use muya_peer::{Peer, Trust};
    use muyad::rpc_bridge::Caller;
    let peer = |trust, id: Option<&str>| Peer { pid: 1, uid: 0, sid: 1, trust, identifier: id.map(str::to_owned), check_us: 0 };
    let ops = [muya_peer::APP_ID, muya_peer::APP_NATIVE_ID];
    assert_eq!(muyad::caller_for(&peer(Trust::Signed, Some(muya_peer::APP_ID)), &ops), Caller::Operator);
    assert_eq!(muyad::caller_for(&peer(Trust::Signed, Some(muya_peer::APP_NATIVE_ID)), &ops), Caller::Operator);
    assert_eq!(muyad::caller_for(&peer(Trust::Signed, Some(muya_peer::MUYACTL_ID)), &ops), Caller::Agent, "muyactl is read-only");
    assert_eq!(muyad::caller_for(&peer(Trust::Signed, None), &ops), Caller::Agent);
    assert_eq!(muyad::caller_for(&peer(Trust::KernelCdhash, Some(muya_peer::APP_ID)), &ops), Caller::Agent);
    assert_eq!(muyad::caller_for(&peer(Trust::DevSameUser, None), &ops), Caller::Operator, "unsigned dev build: unchanged");
}

/// Writes a stored-output file for `u` with the same key source the daemon will use (dev builds: a state-dir file).
fn write_stored(b: &Bundle, u: &str, seq: u64, base: &[u8], segment: &[u8]) {
    let src = muya_core::scrollback::select_key_source(None, true, false, &b.state, "unused");
    let hub = muyad::scrollback_host::Hub::start(&b.state, src);
    assert_eq!(hub.wait_key(Duration::from_secs(5)), muyad::scrollback_host::KeyState::Ready);
    assert!(hub.submit(muyad::scrollback_host::Job::Base { uuid: u.into(), seq, snapshot: base.to_vec() }));
    assert!(hub.submit(muyad::scrollback_host::Job::Segment { uuid: u.into(), seq, data: segment.to_vec() }));
    hub.sync();
    let r = hub.read(u).expect("stored");
    assert_eq!(r.end_seq, seq + segment.len() as u64);
}

/// AC63 (parallelism half) and AC18 (daemon half): ten entries, each spawn held in flight; never more than
/// `RESTORE_PARALLELISM` at once, and the pass finishes with the app that started it gone.
#[test]
fn restore_parallelism_is_bounded_and_the_app_may_leave() {
    let b = Bundle::new("rs-par");
    let ids = shells(&b, 0x9a, 10);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { restore_spawn_pause: Duration::from_millis(300), ..hooks() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], true);
    drop(app);
    std::thread::sleep(Duration::from_millis(200));
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let st = wait_restored(&mut app, 10, Duration::from_secs(30));
    assert_eq!(st["max_in_flight"], muyad::restore::RESTORE_PARALLELISM, "{st}");
    assert_eq!(st["spawn_attempts"], 10, "{st}");
    let mut live = live_uuids(&m);
    live.sort();
    assert_eq!(live, ids);
}

/// Idempotency (§2.1 `restore.begin`): concurrent `restore.begin` calls and passes run beside each other (a muyad
/// racing its successor) claim each entry once: eight spawn attempts for eight entries, one session per UUID.
#[test]
fn restore_concurrent_passes_claim_each_entry_once() {
    let b = Bundle::new("rs-idem");
    let ids = shells(&b, 0x1de, 8);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { restore_spawn_pause: Duration::from_millis(150), ..hooks() });
    let mut threads = Vec::new();
    for i in 0..8 {
        let m = m.clone();
        threads.push(std::thread::spawn(move || {
            if i % 2 == 0 {
                let _ = m.restore_begin(i % 4 == 0);
            } else {
                m.restore_pass_now();
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let st = wait_restored(&mut app, 8, Duration::from_secs(30));
    assert_eq!(st["spawn_attempts"], 8, "each entry claimed once: {st}");
    let mut live = live_uuids(&m);
    live.sort();
    assert_eq!(live, ids);
}

fn seed_deaths(b: &Bundle, n: usize) {
    let now = muyad::registry_now();
    let deaths: Vec<u64> = (0..n as u64).map(|i| now - 60_000 * (i + 1)).collect();
    let f = json!({ "schema": 1, "attempts": [], "deaths": deaths });
    std::fs::write(b.state.join(muyad::handoff::ATTEMPTS_FILE), f.to_string()).unwrap();
}

fn deaths(b: &Bundle) -> usize {
    latch(b)["deaths"].as_array().map_or(0, Vec::len)
}

/// AC60 (daemon half): the third ptyd death within 10 minutes suspends automatic restore: `restore.begin` spawns
/// nothing and the pass is offered, also after a muyad restart; `restore.now` restores everything.
#[test]
fn restore_suspends_after_three_deaths_until_restore_now() {
    let b = Bundle::new("rs-susp");
    let ids = shells(&b, 0x5a5, 3);
    seed_deaths(&b, 2);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    assert_eq!(deaths(&b), 3);
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let st = status(&mut app);
    assert_eq!((st["suspended"].clone(), st["offered"].clone(), st["pending"].clone()), (true.into(), true.into(), 3.into()), "{st}");
    let r = app.rpc("restore.begin", "{}").unwrap();
    assert_eq!((r["started"].clone(), r["offered"].clone()), (false.into(), true.into()), "{r}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(live_uuids(&m).is_empty(), "nothing spawns while paused");
    assert_eq!(status(&mut app)["spawn_attempts"], 0);
    drop(app);
    drop(m);
    // A muyad restart does not lift it (the pass is persisted) and is not a death itself.
    let m = muyad_on(&b, hooks());
    assert_eq!(deaths(&b), 3);
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], false);
    assert_eq!(status(&mut app)["suspended"], true);
    assert_eq!(app.rpc("restore.now", "{}").unwrap()["started"], true);
    let st = wait_restored(&mut app, 3, Duration::from_secs(20));
    assert_eq!((st["suspended"].clone(), st["offered"].clone()), (false.into(), false.into()), "{st}");
    let mut live = live_uuids(&m);
    live.sort();
    assert_eq!(live, ids);
}

/// D19 death counting: a loss of live entries is one death; exits inside the grace window, a reboot, and a restart of
/// muyad alone are not.
#[test]
fn restore_death_counting() {
    // Live entries lost: one death.
    let b = Bundle::new("rs-d1");
    shells(&b, 0xd1, 2);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let _m = muyad_on(&b, hooks());
    assert_eq!(deaths(&b), 1);
    // Only an exited entry inside the grace window: restored, but no live entry was lost.
    let b = Bundle::new("rs-d2");
    let u = uuid(0xd2, 1);
    let now = muyad::registry_now();
    let mut e = entry(&u, &b.work(), "shell", None);
    e["state"] = "exited".into();
    e["exited_at"] = (now - 2_000).into();
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), json!({ "schema": 1, "teardown_at": now, "sessions": [e] }).to_string()).unwrap();
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    assert_eq!(m.registry().unwrap().get(&u).unwrap().state, State::PendingRestore);
    assert_eq!(deaths(&b), 0);
    // A reboot is not a crash loop.
    let b = Bundle::new("rs-d3");
    shells(&b, 0xd3, 1);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { restore_cause: Some("reboot".into()), ..hooks() });
    assert_eq!(m.registry().unwrap().pass().unwrap().cause, muyad::registry::Cause::Reboot);
    assert_eq!(deaths(&b), 0);
    // muyad restarts while ptyd keeps every session: nothing lost, no death.
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    app.rpc("restore.begin", "{}").unwrap();
    wait_restored(&mut app, 1, Duration::from_secs(20));
    drop(app);
    drop(m);
    let _m = muyad_on(&b, hooks());
    assert_eq!(deaths(&b), 0);
}

/// AC61 (daemon half): with cause `reboot` an explicit `resumeOnLaunch: false` offers instead of restoring and
/// `restore.now` restores; without the key the reboot restores; with cause `ptyd_lost` the `false` is ignored.
#[test]
fn restore_reboot_opt_out_matrix() {
    for (case, cause, prefs, auto) in [
        ("rs-opt1", Some("reboot"), Some(r#"{"resumeOnLaunch":false}"#), false),
        ("rs-opt2", Some("reboot"), Some(r#"{"appearance":"Dark"}"#), true),
        ("rs-opt3", None, Some(r#"{"resumeOnLaunch":false}"#), true),
    ] {
        let b = Bundle::new(case);
        let ids = shells(&b, 0x0f, 2);
        if let Some(p) = prefs {
            std::fs::write(b.dir.join("prefs.json"), p).unwrap();
        }
        let _p = Ptyd::start(&b.new, &b.sock, &[]);
        let m = muyad_on(&b, muyad::TestHooks { restore_cause: cause.map(str::to_owned), ..hooks() });
        let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
        let st = status(&mut app);
        assert_eq!(st["cause"], cause.unwrap_or("ptyd_lost"), "{case}: {st}");
        assert_eq!(st["offered"], !auto, "{case}: {st}");
        let r = app.rpc("restore.begin", "{}").unwrap();
        assert_eq!(r["started"], auto, "{case}: {r}");
        let (m, mut app) = if auto {
            (m, app)
        } else {
            std::thread::sleep(Duration::from_millis(800));
            assert!(live_uuids(&m).is_empty(), "{case}: nothing spawned");
            assert!(ids.iter().all(|u| m.registry().unwrap().get(u).unwrap().state == State::PendingRestore), "{case}: entries stay pending");
            // A muyad restart (no boot, no hook) keeps the pass's cause: the opt-out still holds.
            drop(app);
            drop(m);
            let m = muyad_on(&b, hooks());
            let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
            let st = status(&mut app);
            assert_eq!((st["cause"].clone(), st["offered"].clone()), ("reboot".into(), true.into()), "{case} after a muyad restart: {st}");
            assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], false);
            assert_eq!(app.rpc("restore.now", "{}").unwrap()["started"], true);
            (m, app)
        };
        wait_restored(&mut app, 2, Duration::from_secs(20));
        assert_eq!(live_uuids(&m).len(), 2, "{case}");
    }
}

/// AC25 (daemon half): with `MUYA_TEST_DISABLE_DURABLE_RESTORE` nothing is restored, by either call.
#[test]
fn restore_disabled_by_the_hook_restores_nothing() {
    let b = Bundle::new("rs-off");
    shells(&b, 0x0ff, 3);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { disable_durable_restore: true, ..hooks() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["disabled"], true);
    assert_eq!(app.rpc("restore.now", "{}").unwrap()["disabled"], true);
    std::thread::sleep(Duration::from_millis(1000));
    assert!(live_uuids(&m).is_empty());
    let st = status(&mut app);
    assert_eq!((st["pending"].clone(), st["spawn_attempts"].clone(), st["disabled"].clone()), (3.into(), 0.into(), true.into()), "{st}");
}

/// AC21 / AC48b (daemon half): the new ptyd image dies right after the exec and the old one is restarted; the lost
/// sessions come back by restore once with cause `handoff_failed`, and three further muyad starts restore nothing.
#[test]
fn restore_after_a_failed_handoff_runs_once() {
    if !login_is_zsh() {
        return eprintln!("skipped: the login shell is not zsh");
    }
    fake_claude();
    let b = Bundle::new("rs-hf");
    let first = Ptyd::start(&b.old, &b.sock, &[("MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC", "1")]);
    let restarted = Arc::new(std::sync::Mutex::new(None::<Ptyd>));
    let launchd = {
        let (old, sock, restarted) = (b.old.clone(), b.sock.clone(), restarted.clone());
        let mut first = first;
        std::thread::spawn(move || {
            let _ = first.child.wait();
            *restarted.lock().unwrap() = Some(Ptyd::start(&old, &sock, &[]));
        })
    };
    let m1 = muyad_on(&b, hooks());
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    // Closed first, so the old ids below are not reused by the restarted ptyd (its ids start at 1 again).
    for _ in 0..4 {
        let (d, _) = app.spawn(&[SH, "-c", "sleep 600"], &b.work());
        app.send(Control::Close { id: d });
    }
    let (gone, _) = app.spawn(&[SH, "-c", "exit 0"], &b.work());
    wait_until("exit seen", Duration::from_secs(10), || m1.sessions().iter().any(|s| s.id == gone && s.exited.is_some()));
    let (id, _) = app.spawn(&[SH, "-c", "sleep 600"], &b.work());
    let u = m1.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).unwrap();
    let ug = m1.sessions().into_iter().find(|s| s.id == gone).and_then(|s| s.uuid).unwrap();
    wait_until("exit recorded", Duration::from_secs(5), || m1.registry().unwrap().get(&ug).is_some_and(|e| e.state == State::Exited));
    let p = json!({ "uuid": u, "kind": "claude", "agent_session_id": "rs-hf-c", "resume_argv": ["claude", "--resume", "rs-hf-c"] });
    app.rpc("sessions.annotate", &p.to_string()).unwrap();
    assert_eq!(m1.evaluate(), Some("handoff_failed"));
    launchd.join().unwrap();
    let st = status(&mut app);
    // The shell that exited seconds before the loss comes back too (D18 grace window).
    assert_eq!((st["cause"].clone(), st["pending"].clone()), ("handoff_failed".into(), 2.into()), "{st}");
    app.rpc("restore.begin", "{}").unwrap();
    wait_restored(&mut app, 2, Duration::from_secs(20));
    wait_until("conversation resumed", Duration::from_secs(15), || resumed("rs-hf-c") == 1);
    // The old exited terminal of a restored UUID is retired: one terminal per UUID, so closing never hits the wrong one.
    let with_ug = m1.sessions().into_iter().filter(|s| s.uuid.as_deref() == Some(ug.as_str())).count();
    assert_eq!(with_ug, 1, "{:?}", m1.sessions());
    assert!(m1.sessions().iter().all(|s| s.id != gone), "old id {gone} retired");
    drop(app);
    drop(m1);
    for _ in 0..3 {
        let m = muyad_on(&b, hooks());
        let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
        assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], false, "no restore loop");
        let st = status(&mut app);
        assert_eq!((st["cause"].clone(), st["pending"].clone(), st["done"].clone()), ("handoff_failed".into(), 0.into(), 2.into()), "{st}");
        let mut live = live_uuids(&m);
        live.sort();
        let mut want = vec![u.clone(), ug.clone()];
        want.sort();
        assert_eq!(live, want);
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(resumed("rs-hf-c"), 1, "each conversation resumed once in the whole run");
    drop(restarted);
}

/// AC63 / AC18 on the real binary: muyad is killed while restore spawns are in flight; its successor completes the
/// pass with no UUID twice, no conversation resumed twice, and never more than four spawns in flight (both logs).
#[test]
fn restore_survives_muyad_death_mid_restore() {
    if !login_is_zsh() {
        return eprintln!("skipped: the login shell is not zsh");
    }
    let log = fake_claude();
    let home = log.parent().unwrap().to_owned();
    let b = Bundle::new("rs-kill");
    let n = 8u16;
    let ids: Vec<String> = (1..=n).map(|i| uuid(0x4b11, i)).collect();
    let convs: Vec<String> = (1..=n).map(|i| format!("rs-kill-c{i}")).collect();
    seed_signed(&b, ids.iter().zip(&convs).map(|(u, c)| entry(u, &b.work(), "claude", Some((c, Some("plan"))))).collect());
    // The binary's own sibling: an image that is not would be replaced when idle (no app here acks that exchange).
    let sibling = Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd");
    assert!(sibling.exists(), "cargo build -p muya-ptyd first");
    let _p = Ptyd::start(&sibling, &b.sock, &[]);
    let msock = b.dir.join("m.sock");
    let run = |pause: &str, tag: &str| {
        let err = std::fs::File::create(b.dir.join(format!("muyad-{tag}.log"))).unwrap();
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_muyad"));
        c.env("HOME", &home).env("MUYA_TEST_RESTORE_SPAWN_PAUSE_MS", pause).arg("--socket").arg(&msock).arg("--ptyd").arg(&b.sock).arg("--state-dir").arg(&b.state).stderr(err);
        let child = c.spawn().unwrap();
        wait_until("muyad serves", Duration::from_secs(15), || msock.exists());
        child
    };
    let first = Reap(run("700", "1"));
    let mut app = RealApp::connect(&msock);
    assert_eq!(app.rpc("restore.begin", json!({})).unwrap()["started"], true);
    let mut last = Value::Null;
    let end = Instant::now() + Duration::from_secs(20);
    while !last["done"].as_u64().is_some_and(|d| d >= 1 && d < n as u64) {
        if Instant::now() >= end {
            let _ = std::fs::copy(b.dir.join("muyad-1.log"), std::env::temp_dir().join("rs-kill-muyad-1.log"));
            panic!("restore under way: {last}");
        }
        last = app.rpc("restore.status", json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(first);
    let _ = std::fs::remove_file(&msock);
    let _second = Reap(run("0", "2"));
    let mut app = RealApp::connect(&msock);
    let deadline = Instant::now() + Duration::from_secs(40);
    let st = loop {
        let _ = app.rpc("restore.begin", json!({}));
        let st = app.rpc("restore.status", json!({})).unwrap();
        if st["pending"] == 0 && st["done"] == n && st["running"] == false {
            break st;
        }
        assert!(Instant::now() < deadline, "not completed: {st}");
        std::thread::sleep(Duration::from_millis(200));
    };
    let reg = app.rpc("sessions.registry", json!({})).unwrap();
    let uu: Vec<String> = reg["sessions"].as_array().unwrap().iter().map(|e| e["uuid"].as_str().unwrap().to_owned()).collect();
    assert!(no_duplicates(&uu) && uu.len() == n as usize, "{reg}");
    assert!(reg["sessions"].as_array().unwrap().iter().all(|e| e["state"] == "live"), "{reg}");
    wait_until("every conversation resumed", Duration::from_secs(20), || convs.iter().all(|c| resumed(c) >= 1));
    std::thread::sleep(Duration::from_millis(500));
    for c in &convs {
        assert_eq!(resumed(c), 1, "{c} resumed once: {st}");
    }
    let mut most = 0;
    for tag in ["1", "2"] {
        let text = std::fs::read_to_string(b.dir.join(format!("muyad-{tag}.log"))).unwrap();
        for l in text.lines().filter(|l| l.starts_with(muyad::restore::IN_FLIGHT_LOG)) {
            // The SIGKILLed first muyad can die between the pieces of one eprintln: such a cut line counts nothing.
            let Some(k) = l.rsplit('(').next().and_then(|r| r.split_whitespace().next()).and_then(|x| x.parse::<usize>().ok()) else { continue };
            most = most.max(k);
        }
    }
    assert!(most >= 1 && most <= muyad::restore::RESTORE_PARALLELISM, "in flight at most 4 (saw {most})");
}

/// Kills (SIGKILL, as a crash would) and reaps a daemon this test started, also when an assertion fails first.
struct Reap(std::process::Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An app on the real muyad's socket.
struct RealApp {
    s: std::os::unix::net::UnixStream,
    dec: Decoder,
    next: u64,
}

impl RealApp {
    fn connect(sock: &Path) -> Self {
        // The socket file can exist before the daemon accepts (loaded machine): retry a refused connect.
        let end = Instant::now() + Duration::from_secs(20);
        let s = loop {
            match std::os::unix::net::UnixStream::connect(sock) {
                Ok(s) => break s,
                Err(e) => {
                    assert!(Instant::now() < end, "connect {}: {e}", sock.display());
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut a = Self { s, dec: Decoder::default(), next: 1 };
        a.send(Control::Hello { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, role: Role::App, build: "restore-test".into() });
        assert!(matches!(a.read_control(), Control::Welcome { .. }));
        a
    }
    fn send(&mut self, c: Control) {
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
    }
    fn read_control(&mut self) -> Control {
        loop {
            if let Some(Frame::Control(c)) = self.dec.next_frame().unwrap() {
                return c;
            }
            let mut buf = [0u8; 65536];
            let n = self.s.read(&mut buf).unwrap();
            assert!(n > 0, "muyad closed");
            self.dec.push(&buf[..n]);
        }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let req = self.next;
        self.next += 1;
        self.send(Control::Rpc { req, method: method.into(), params: params.to_string() });
        loop {
            if let Control::RpcReply { req: r, ok, result } = self.read_control()
                && r == req
            {
                return if ok { Ok(serde_json::from_str(&result).unwrap()) } else { Err(result) };
            }
        }
    }
}

/// A ptyd stand-in holding one session with `uuid` whose ring is `start..start+ring.len()`.
fn ring_ptyd(sock: &Path, u: &str, start: u64, ring: &'static [u8]) -> std::thread::JoinHandle<()> {
    let _ = std::fs::remove_file(sock);
    let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
    let u = u.to_owned();
    std::thread::spawn(move || {
        let Ok((s, _)) = listener.accept() else { return };
        let mut w = s.try_clone().unwrap();
        let mut r = s;
        let (mut dec, mut buf) = (Decoder::default(), [0u8; 65536]);
        let end = start + ring.len() as u64;
        let say = |w: &mut std::os::unix::net::UnixStream, f: Frame| {
            let _ = w.write_all(&f.encode());
        };
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => dec.push(&buf[..n]),
            }
            while let Ok(Some(f)) = dec.next_frame() {
                let Frame::Control(c) = f else { continue };
                match c {
                    Control::Hello { .. } => say(&mut w, Frame::Control(Control::Welcome { major: muya_proto::PROTO_MAJOR, minor: muya_proto::MINOR_HANDOFF, server_build: "0.1.0+5.0.99".into() })),
                    Control::List => {
                        let info = SessionInfo { id: 1, pid: std::process::id() as i32, cols: 80, rows: 24, end_seq: end, exited: None, cwd: "/".into(), uuid: Some(u.clone()) };
                        say(&mut w, Frame::Control(Control::Sessions { sessions: vec![info] }));
                    }
                    Control::Unpark { .. } => say(&mut w, Frame::Control(Control::NotParked)),
                    Control::Attach { id } => {
                        say(&mut w, Frame::Control(Control::Attached { id, start_seq: start, end_seq: end, modes: String::new() }));
                        say(&mut w, Frame::Output { session: id, seq: start, data: ring.to_vec() });
                    }
                    _ => say(&mut w, Frame::Control(Control::Ok)),
                }
            }
        }
    })
}

/// P2.5 (unplanned muyad restart): a session ptyd still holds is rebuilt from its stored output plus the ring bytes
/// after it when they meet; with a gap between them only the ring is used (the control).
#[test]
fn restore_unplanned_restart_uses_stored_output_and_ring_tail() {
    for (case, ring_start, want_stored) in [("rs-tail", 50u64, true), ("rs-gap", 60u64, false)] {
        let b = Bundle::new(case);
        let u = uuid(0x7a11, 1);
        seed(&b, vec![entry(&u, "/", "shell", None)]);
        // File: base at seq 40 + one segment 40..52; ring from `ring_start`, its first bytes repeating the file's end.
        write_stored(&b, &u, 40, b"\x1bcSTORED-BASE\r\n", b"STORED-SEG\r\n");
        let _fake = ring_ptyd(&b.sock, &u, ring_start, b"\r\nRING-TAIL\r\n");
        let m = muyad_on(&b, hooks());
        let id = m.sessions()[0].id;
        wait_until("ring applied", Duration::from_secs(10), || text(&m, id).contains("TAIL"));
        let t = text(&m, id);
        assert_eq!(t.contains("STORED-BASE") && t.contains("STORED-SEG"), want_stored, "{case}: {t:?}");
        assert!(!t.contains("restored"), "a session that never died gets no restored line: {t:?}");
        if want_stored {
            assert_eq!(t.matches("RING-TAIL").count(), 1, "the ring repeats nothing: {t:?}");
            assert!(t.find("STORED-SEG") < t.find("RING-TAIL"), "{t:?}");
        }
        assert_eq!(m.registry().unwrap().get(&u).unwrap().state, State::Live);
    }
}

/// Close by UUID (P2.2 open item): a pending entry is removed with its stored output; a claimed one is refused; an
/// agent caller is refused.
#[test]
fn restore_close_by_uuid_of_a_pending_entry() {
    let b = Bundle::new("rs-close");
    let ids = shells(&b, 0xc1, 2);
    write_stored(&b, &ids[0], 0, b"\x1bcX\r\n", b"Y\r\n");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, hooks());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let file = muya_core::scrollback::file_path(&b.state.join(muya_core::scrollback::DIR_NAME), &ids[0]).unwrap();
    assert!(file.exists());
    assert_eq!(app.rpc("sessions.close", &json!({ "uuid": ids[0] }).to_string()).unwrap()["closed"], "entry");
    wait_until("stored output removed", Duration::from_secs(5), || !file.exists());
    assert!(m.registry().unwrap().get(&ids[0]).is_none());
    assert!(m.registry().unwrap().begin_spawn(&ids[1]), "claimed by a restore");
    assert!(app.rpc("sessions.close", &json!({ "uuid": ids[1] }).to_string()).unwrap_err().starts_with("BadRequest:"));
    let rpc = muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m));
    let agent = rpc.call_as(muyad::rpc_bridge::Caller::Agent, "restore.now", "{}", &Default::default());
    assert!(agent.unwrap_err().starts_with("BadRequest:"), "app-only");
    assert!(app.rpc("sessions.close", &json!({ "uuid": uuid(0xc1, 9) }).to_string()).unwrap_err().starts_with("NoSuchSession:"));
}

/// D24 reset after replay: on the primary screen the last stored row survives the restored line; a replay that ends on
/// the alternate screen comes back to the primary rows with the cursor below them.
#[test]
fn restore_mode_reset_keeps_the_last_rows_on_either_screen() {
    let show = |stored: &[u8]| {
        let r = muya_core::scrollback::Replay { base_seq: 0, end_seq: 0, base: stored.to_vec(), segments: vec![] };
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || muyad::actor::run(1, 0, 40, 10, rx, |_: &[u8]| {}, true, None));
        tx.send(muyad::actor::Cmd::Restore { seq: 0, data: r.stream() }).unwrap();
        tx.send(muyad::actor::Cmd::Replayed { modes: String::new() }).unwrap();
        let (reply, got) = std::sync::mpsc::channel();
        tx.send(muyad::actor::Cmd::Text { reply }).unwrap();
        let text = got.recv_timeout(Duration::from_secs(5)).unwrap();
        tx.send(muyad::actor::Cmd::Stop).unwrap();
        t.join().unwrap();
        text
    };
    let t = show(b"\x1bcROW-1\r\nROW-2\r\nROW-3\r\n");
    assert!(t.contains("ROW-3") && t.find("ROW-3") < t.find("\u{2014} restored"), "{t:?}");
    let t = show(b"\x1bcPRI-1\r\nPRI-2\r\n\x1b[?1049h\x1b[HALT-SCREEN");
    assert!(!t.contains("ALT-SCREEN"), "{t:?}");
    assert!(t.contains("PRI-2") && t.find("PRI-2") < t.find("\u{2014} restored"), "{t:?}");
}

/// §2.1 "the exchange completes before restore.begin spawns anything": a ptyd that is not the sibling and holds no
/// session is not replaced while a restore pass runs (the replacement would end the spawns it gates).
#[test]
fn restore_is_never_overlapped_by_an_idle_replacement() {
    let b = Bundle::new("rs-idle");
    let ids = shells(&b, 0x1d1e, 6);
    let _p = Ptyd::start(&b.old, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { restore_spawn_pause: Duration::from_millis(800), disable_handoff: true, ..hooks() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(app.rpc("restore.begin", "{}").unwrap()["started"], true);
    // Inside the pause no restored session is live yet: idle by session count alone.
    wait_until("spawns in flight", Duration::from_secs(5), || m.restore_status()["in_flight"].as_u64().is_some_and(|n| n > 0));
    assert!(live_uuids(&m).is_empty(), "{:?}", m.sessions());
    let verdict = m.evaluate();
    assert_eq!(m.replace_jobs_sent(), 0, "no idle replacement during a restore (evaluate: {verdict:?})");
    let st = wait_restored(&mut app, 6, Duration::from_secs(30));
    assert_eq!(st["failed"], json!([]), "{st}");
    let mut live = live_uuids(&m);
    live.sort();
    assert_eq!(live, ids);
}

/// AC27 (daemon half): with no scrollback key the sessions are still restored, without waiting for `KEY_WAIT`, and
/// `restore.status.output` is `unavailable`; nothing is written under `scrollback/`.
#[test]
fn restore_without_a_key_restores_and_reports_output_unavailable() {
    let b = Bundle::new("rs-nokey");
    let ids = shells(&b, 0x0e, 2);
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let m = muyad_on(&b, muyad::TestHooks { no_scrollback_key: true, ..hooks() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let t = Instant::now();
    app.rpc("restore.begin", "{}").unwrap();
    let st = wait_restored(&mut app, 2, Duration::from_secs(20));
    assert!(t.elapsed() < muya_core::scrollback::KEY_WAIT, "took {:?}", t.elapsed());
    assert_eq!(st["output"], "unavailable", "{st}");
    let mut live = live_uuids(&m);
    live.sort();
    assert_eq!(live, ids);
    let dir = b.state.join(muya_core::scrollback::DIR_NAME);
    assert!(std::fs::read_dir(&dir).map_or(true, |mut d| d.next().is_none()), "nothing under scrollback/");
}
