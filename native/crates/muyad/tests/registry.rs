//! PRD update-keeps-sessions P2.1 / P2.4 on a real ptyd: the registry and the encrypted scrollback as the daemon writes
//! them (AC56, the unit halves of AC23 / AC24 / AC27 / AC43, the daemon half of AC26 and AC57).

mod common;

use common::*;
use muya_proto::Control;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

fn start(tag: &str, hooks: muyad::TestHooks) -> (Bundle, Ptyd, std::sync::Arc<muyad::Muyad>, App) {
    let b = Bundle::new(tag);
    let p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    m.set_test_hooks(hooks);
    m.start_persistence();
    let app = App::connect(&m, muya_proto::PROTO_MINOR);
    (b, p, m, app)
}

fn registry_file(b: &Bundle) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(b.state.join(muyad::registry::REGISTRY_FILE)).unwrap()).unwrap()
}

fn uuid_of(m: &muyad::Muyad, id: u64) -> String {
    m.sessions().into_iter().find(|s| s.id == id).and_then(|s| s.uuid).expect("session has a uuid")
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn grep_dir(dir: &Path, needle: &[u8]) -> Vec<String> {
    let mut hits = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            hits.extend(grep_dir(&p, needle));
        } else if std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle)) {
            hits.push(p.display().to_string());
        }
    }
    hits
}

/// AC56: the environment a session was spawned with never reaches the registry; `sessions.annotate` refuses an argv
/// off the allow-list with `BadRequest`, and an environment field is not even a known parameter.
#[test]
fn registry_has_no_env() {
    let (b, _p, m, mut app) = start("reg-env", Default::default());
    // Assembled at run time so the source holds no copy of the marker.
    let marker = format!("ENV-MARKER-{}-{}", std::process::id(), 7 * 6);
    app.send(Control::Spawn {
        argv: vec!["/bin/sh".into(), "-c".into(), "sleep 600".into()],
        cwd: b.work(),
        env: vec![("SECRET_TOKEN".into(), marker.clone()), ("MUYA_NOTE".into(), marker.clone())],
        cols: 80,
        rows: 24,
        uuid: None,
    });
    let id = app
        .control(Duration::from_secs(15), |c| match c {
            Control::Spawned { id, .. } => Some(*id),
            _ => None,
        })
        .expect("spawned");
    let uuid = uuid_of(&m, id);
    let reg = registry_file(&b);
    assert_eq!(reg["sessions"][0]["uuid"], uuid.as_str());
    assert_eq!(reg["sessions"][0]["state"], "live");
    let raw = std::fs::read(b.state.join(muyad::registry::REGISTRY_FILE)).unwrap();
    assert!(!raw.windows(marker.len()).any(|w| w == marker.as_bytes()), "the env marker is not in the registry");
    assert!(!String::from_utf8_lossy(&raw).contains("SECRET_TOKEN"), "nor the variable name");
    assert!(grep_dir(&b.state, marker.as_bytes()).is_empty(), "nor anywhere in the state dir");

    let refused = [
        format!(r#"{{"uuid":"{uuid}","kind":"claude","agent_session_id":"c1","resume_argv":["sh","-c","id"]}}"#),
        format!(r#"{{"uuid":"{uuid}","kind":"claude","agent_session_id":"c1","permission_mode":"plan","resume_argv":["claude","--resume","c1","--dangerously-skip-permissions"]}}"#),
        format!(r#"{{"uuid":"{uuid}","kind":"codex","agent_session_id":"t1","resume_argv":["codex","resume","t1","--sandbox","danger-full-access"]}}"#),
        format!(r#"{{"uuid":"{uuid}","kind":"shell","env":{{"A":"{marker}"}}}}"#),
        format!(r#"{{"uuid":"{uuid}","kind":"claude","agent_session_id":"--dangerously-skip-permissions","resume_argv":["claude","--resume","--dangerously-skip-permissions"]}}"#),
        format!(r#"{{"uuid":"{uuid}","kind":"codex","agent_session_id":"--yolo","resume_argv":["codex","resume","--yolo"]}}"#),
    ];
    for p in &refused {
        let e = app.rpc("sessions.annotate", p).unwrap_err();
        assert!(e.starts_with("BadRequest"), "{p} -> {e}");
    }
    let ok = format!(
        r#"{{"uuid":"{uuid}","kind":"claude","agent_session_id":"c1","permission_mode":"acceptEdits","resume_argv":["claude","--resume","c1","--permission-mode","acceptEdits"]}}"#
    );
    assert_eq!(app.rpc("sessions.annotate", &ok).unwrap()["ok"], true);
    let reg = registry_file(&b);
    assert_eq!(reg["sessions"][0]["kind"], "claude");
    assert_eq!(reg["sessions"][0]["permission_mode"], "acceptEdits");
    assert_eq!(reg["sessions"][0]["resume_argv"][3], "--permission-mode");
    let e = app.rpc("sessions.annotate", r#"{"uuid":"11111111-2222-4333-8444-555555555555","kind":"shell"}"#).unwrap_err();
    assert!(e.starts_with("NoSuchSession"), "{e}");
    let wire = app.rpc("sessions.registry", "{}").unwrap();
    assert_eq!(wire["schema"], 1);
    assert_eq!(wire["sessions"][0]["agent_session_id"], "c1");
    assert!(wire["sessions"][0].get("resume_argv").is_none(), "the wire shape of §2.1");
}

/// AC26 (daemon half): an unknown higher schema is left byte-identical and `upgrade.status` says so.
#[test]
fn registry_higher_schema_is_reported_in_upgrade_status() {
    let b = Bundle::new("reg-future");
    let future = br#"{"schema":9,"sessions":[],"something_new":true}"#;
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), future).unwrap();
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    m.start_persistence();
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, _) = app.spawn(&["/bin/sh", "-c", "exit 0"], &b.work());
    wait_until("exit seen", Duration::from_secs(10), || m.sessions().iter().any(|s| s.id == id && s.exited.is_some()));
    let st = app.rpc("upgrade.status", "{}").unwrap();
    assert_eq!(st["registry_unreadable"], true, "{st}");
    assert_eq!(st["registry_stale"], false);
    assert_eq!(std::fs::read(b.state.join(muyad::registry::REGISTRY_FILE)).unwrap(), future, "byte-identical");
}

/// AC24 (unit half): Close removes the stored output and the entry; an exit keeps the entry as `exited`.
/// AC23 (unit half): `0700` directory, `0600` files, ciphertext only, bounded. AC43: the dev key is a state-dir file.
#[test]
fn scrollback_close_removes_file_and_entry_exit_keeps_entry() {
    let (b, _p, m, mut app) = start("sb-close", Default::default());
    let hub = m.scrollback_hub().unwrap();
    assert_eq!(hub.wait_key(Duration::from_secs(5)), muyad::scrollback_host::KeyState::Ready);
    // AC43: no Team ID in a test build, so the key is a 0600 file in the throwaway state dir.
    assert!(muya_peer::own_team().is_none() && muya_peer::own_dev_signed());
    assert_eq!(mode(&b.state.join(muya_core::scrollback::KEY_FILE)), 0o600);
    let script = r#"i=0; while [ $i -lt 3000 ]; do echo "MAR""KER-$i-0123456789abcdef0123456789abcdef"; i=$((i+1)); done; sleep 600"#;
    let (a, _) = app.spawn(&["/bin/sh", "-c", script], &b.work());
    let (x, _) = app.spawn(&["/bin/sh", "-c", "echo bye; sleep 1; exit 3"], &b.work());
    let (ua, ux) = (uuid_of(&m, a), uuid_of(&m, x));
    let fa = hub.dir().join(format!("{ua}.bin"));
    wait_until("output persisted", Duration::from_secs(20), || {
        hub.read(&ua).is_some_and(|r| String::from_utf8_lossy(&r.stream()).contains("MARKER-2999-"))
    });
    assert_eq!(mode(hub.dir()), 0o700);
    assert_eq!(mode(&fa), 0o600);
    assert!(grep_dir(&b.state, b"MARKER-").is_empty(), "no plaintext at rest");
    let cap = 2 * muya_core::scrollback::SCROLLBACK_PERSIST_BYTES as u64 + 128 * 1024;
    assert!(std::fs::metadata(&fa).unwrap().len() <= cap);

    wait_until("x exited", Duration::from_secs(10), || m.registry().unwrap().get(&ux).is_some_and(|e| e.state == muyad::registry::State::Exited));
    let ex = m.registry().unwrap().get(&ux).unwrap();
    assert!(ex.exited_at.is_some_and(|t| t > 0));
    let reg = registry_file(&b);
    let row = reg["sessions"].as_array().unwrap().iter().find(|e| e["uuid"] == ux.as_str()).unwrap().clone();
    assert_eq!(row["state"], "exited");
    assert!(row["exited_at"].as_u64().is_some());

    app.send(Control::Close { id: a });
    wait_until("closed session leaves nothing", Duration::from_secs(10), || !fa.exists() && m.registry().unwrap().get(&ua).is_none());
    assert!(registry_file(&b)["sessions"].as_array().unwrap().iter().all(|e| e["uuid"] != ua.as_str()));
    // The exited one is still there until it too is closed.
    assert!(m.registry().unwrap().get(&ux).is_some());
    app.send(Control::Close { id: x });
    wait_until("exited session closed", Duration::from_secs(10), || {
        m.registry().unwrap().get(&ux).is_none() && !hub.dir().join(format!("{ux}.bin")).exists()
    });
}

/// AC27 (unit half): no key means no file under `scrollback/` and `output: unavailable`; sessions run normally.
#[test]
fn scrollback_no_key_writes_nothing() {
    let (b, _p, m, mut app) = start("sb-nokey", muyad::TestHooks { no_scrollback_key: true, ..Default::default() });
    let hub = m.scrollback_hub().unwrap();
    assert_eq!(hub.wait_key(Duration::from_secs(5)), muyad::scrollback_host::KeyState::Unavailable);
    assert_eq!(hub.output(), "unavailable");
    let (id, _) = app.spawn(&["/bin/sh", "-c", "echo hello-$((40+2)); sleep 600"], &b.work());
    wait_until("output shown", Duration::from_secs(10), || text(&m, id).contains("hello-42"));
    std::thread::sleep(muya_core::scrollback::FLUSH_MAX_AGE + Duration::from_secs(1));
    let files: Vec<_> = std::fs::read_dir(b.state.join("scrollback")).into_iter().flatten().flatten().collect();
    assert!(files.is_empty(), "nothing under scrollback/: {files:?}");
    assert!(!b.state.join(muya_core::scrollback::KEY_FILE).exists(), "no key file either");
    assert!(m.registry().unwrap().get(&uuid_of(&m, id)).is_some(), "the registry still works");
}

/// D24 `ENOSPC` in the daemon: the session's file is removed, its output is unavailable, and the terminal keeps going.
#[test]
fn scrollback_enospc_drops_the_file_and_output_keeps_flowing() {
    let (b, _p, m, mut app) = start("sb-enospc", Default::default());
    let hub = m.scrollback_hub().unwrap();
    hub.wait_key(Duration::from_secs(5));
    let (id, _) = app.spawn(&["/bin/sh", "-c", "read x; echo first-$x; read y; echo second-$y; sleep 600"], &b.work());
    let uuid = uuid_of(&m, id);
    let f = hub.dir().join(format!("{uuid}.bin"));
    wait_until("base written", Duration::from_secs(10), || f.exists());
    hub.submit(muyad::scrollback_host::Job::FailNext { uuid: uuid.clone(), errno: libc::ENOSPC });
    app.input(id, b"a\n");
    wait_until("first line", Duration::from_secs(10), || text(&m, id).contains("first-a"));
    wait_until("file dropped", Duration::from_secs(10), || !f.exists() && hub.session_failed(&uuid));
    app.input(id, b"b\n");
    wait_until("output keeps flowing", Duration::from_secs(10), || text(&m, id).contains("second-b"));
    std::thread::sleep(muya_core::scrollback::FLUSH_MAX_AGE);
    assert!(!f.exists(), "nothing is written for that session again");
}

/// AC57 (the gate half): replayed stored output that holds device-attribute and status queries writes 0 bytes to the
/// PTY, because replay runs under the reply-suppression gate; the control without the gate answers them.
#[test]
fn scrollback_replay_under_the_gate_answers_nothing() {
    let replay = muya_core::scrollback::Replay {
        base_seq: 0,
        end_seq: 0,
        base: b"\x1bcprompt$ \x1b[c\x1b[5n".to_vec(),
        segments: vec![(14, b"\x1b[6n\x1b[>c\x1b[?u".to_vec())],
    };
    let run = |replaying: bool| {
        let (tx, rx) = std::sync::mpsc::channel();
        let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let w = written.clone();
        let t = std::thread::spawn(move || muyad::actor::run(1, 0, 80, 24, rx, move |d: &[u8]| w.lock().unwrap().extend_from_slice(d), replaying, None));
        tx.send(muyad::actor::Cmd::Output { seq: 0, data: replay.stream() }).unwrap();
        tx.send(muyad::actor::Cmd::Replayed { modes: String::new() }).unwrap();
        let (r, l) = std::sync::mpsc::channel();
        tx.send(muyad::actor::Cmd::Text { reply: r }).unwrap();
        let shown = l.recv_timeout(Duration::from_secs(5)).unwrap();
        tx.send(muyad::actor::Cmd::Stop).unwrap();
        t.join().unwrap();
        let out = written.lock().unwrap().clone();
        (out, shown)
    };
    let (gated, shown) = run(true);
    assert!(gated.is_empty(), "replay wrote {} bytes to the PTY: {gated:?}", gated.len());
    assert!(shown.ends_with("\u{2014} restored \u{2014}"), "{shown:?}");
    let (control, _) = run(false);
    assert!(!control.is_empty(), "control: without the gate the queries are answered");
}

/// D18 / AC26: `SIGTERM` to the real binary writes `teardown_at`, keeps the default exit status, and the liveness
/// marker ticks. Throwaway sockets, state dir and `HOME`: nothing of the operator's is touched.
#[test]
fn registry_sigterm_writes_teardown_at() {
    use std::os::unix::process::ExitStatusExt;
    let dir = std::path::PathBuf::from(format!("/tmp/mhd-sigterm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    // A linked muyad: before its first link it leaves the previous teardown reference alone.
    let _ptyd = Ptyd::start(&hooked_ptyd(), &dir.join("p.sock"), &[]);
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env("HOME", dir.join("home"))
        .arg("--socket")
        .arg(dir.join("m.sock"))
        .arg("--ptyd")
        .arg(dir.join("p.sock"))
        .arg("--state-dir")
        .arg(&dir)
        .spawn()
        .unwrap();
    wait_until("muyad serves", Duration::from_secs(15), || dir.join("m.sock").exists());
    wait_until("liveness marker", Duration::from_secs(10), || dir.join(muyad::registry::LIVENESS_FILE).exists());
    let before = muyad::registry_now();
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let st = child.wait().unwrap();
    assert_eq!(st.signal(), Some(libc::SIGTERM), "the default action still ends it: {st:?}");
    let reg: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(muyad::registry::REGISTRY_FILE)).unwrap()).unwrap();
    let at = reg["teardown_at"].as_u64().expect("teardown_at written");
    assert!(at >= before && at <= muyad::registry_now(), "{at}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn seed_live_entry(b: &Bundle, uuid: &str) {
    let doc = serde_json::json!({ "schema": 1, "sessions": [ { "uuid": uuid, "id": 1, "pid": 4242, "cwd": "/w", "kind": "shell", "state": "live" } ] });
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), doc.to_string()).unwrap();
}

/// D7: a ptyd below 1.4 never lists UUIDs, so its running sessions must not be judged "not held" (they would be
/// restored a second time). The control links the same seeded registry to a 1.4 stand-in.
#[test]
fn registry_pre_1_4_ptyd_is_not_judged() {
    const U: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
    for (minor, want) in [(3u16, muyad::registry::State::Live), (muya_proto::MINOR_HANDOFF, muyad::registry::State::PendingRestore)] {
        let b = Bundle::new(&format!("reg-minor{minor}"));
        seed_live_entry(&b, U);
        let _fake = FakePtyd::start(&b.sock, minor, Script::Never);
        let (m, _) = b.muyad_on_fake();
        assert_eq!(m.registry().unwrap().get(U).unwrap().state, want, "ptyd minor {minor}");
        assert_eq!(m.last_reconciled().is_some(), minor >= muya_proto::MINOR_HANDOFF);
    }
}

/// D24 rows: a real 4000-row snapshot over 1 MiB is cut to the newest rows at a row boundary, and a fresh terminal
/// fed the stored stream shows them.
#[test]
fn scrollback_real_snapshot_is_bounded_and_replays() {
    let (b, _p, m, mut app) = start("sb-deep", Default::default());
    let hub = m.scrollback_hub().unwrap();
    hub.wait_key(Duration::from_secs(5));
    let deep = r#"perl -e 'for $i (1..4000) { print "L$i "; for $j (1..60) { printf "\e[38;5;%dmx", $j } print "\e[0m\n" } print "DONE\n"'; sleep 600"#;
    let (id, _) = app.spawn(&["/bin/sh", "-c", deep], &b.work());
    let uuid = uuid_of(&m, id);
    wait_until("deep output printed", Duration::from_secs(60), || text(&m, id).contains("DONE"));
    wait_until("persisted", Duration::from_secs(20), || hub.read(&uuid).is_some_and(|r| String::from_utf8_lossy(&r.stream()).contains("DONE")));
    let r = hub.read(&uuid).unwrap();
    let max = muya_core::scrollback::SCROLLBACK_PERSIST_BYTES;
    // The raw output is several MiB: the base must be a cut snapshot, not a reset alone.
    assert!(r.base.len() <= max, "base {} bytes", r.base.len());
    assert!(r.base.len() > max / 2, "base holds rows, not just a reset: {} bytes", r.base.len());
    assert!(String::from_utf8_lossy(&r.base).contains("L3999 ") || r.segments.iter().any(|(_, s)| String::from_utf8_lossy(s).contains("L3999 ")));
    let file = hub.dir().join(format!("{uuid}.bin"));
    assert!(std::fs::metadata(&file).unwrap().len() <= 2 * max as u64 + 128 * 1024);
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || muyad::actor::run(9, 0, 80, 24, rx, |_: &[u8]| {}, true, None));
    tx.send(muyad::actor::Cmd::Output { seq: 0, data: r.stream() }).unwrap();
    tx.send(muyad::actor::Cmd::Replayed { modes: String::new() }).unwrap();
    let (rt, rl) = std::sync::mpsc::channel();
    tx.send(muyad::actor::Cmd::Text { reply: rt }).unwrap();
    let shown = rl.recv_timeout(Duration::from_secs(10)).unwrap();
    tx.send(muyad::actor::Cmd::Stop).unwrap();
    t.join().unwrap();
    let rows = shown.lines().filter(|l| l.starts_with('L')).count();
    assert!(shown.contains("L4000 ") && shown.contains("DONE"), "newest rows replayed");
    assert!(rows > 500 && !shown.contains("L1 x"), "{rows} rows: the oldest were cut, many kept");
}

/// Backpressure is not failure: while the I/O thread is held, a full queue skips writes; afterwards every session
/// re-bases and both files are readable, none is marked failed.
#[test]
fn scrollback_full_queue_rebases_instead_of_failing() {
    let (b, _p, m, mut app) = start("sb-full", Default::default());
    let hub = m.scrollback_hub().unwrap();
    hub.wait_key(Duration::from_secs(5));
    let (q, _) = app.spawn(&["/bin/sh", "-c", "read x; echo quiet-$x; sleep 600"], &b.work());
    let (f, _) = app.spawn(&["/bin/sh", "-c", "read x; echo flood-$x; sleep 600"], &b.work());
    let (uq, uf) = (uuid_of(&m, q), uuid_of(&m, f));
    wait_until("bases", Duration::from_secs(10), || hub.read(&uq).is_some() && hub.read(&uf).is_some());
    hub.submit(muyad::scrollback_host::Job::Stall { ms: 3000 });
    for i in 0..300u64 {
        hub.submit(muyad::scrollback_host::Job::Segment { uuid: uf.clone(), seq: 1_000_000 + i, data: vec![b'z'; 1024] });
    }
    assert!(hub.needs_rebase(&uf), "the queue filled up");
    app.input(q, b"ok\n");
    app.input(f, b"ok\n");
    wait_until("output shown", Duration::from_secs(10), || text(&m, q).contains("quiet-ok") && text(&m, f).contains("flood-ok"));
    wait_until("both re-based and readable", Duration::from_secs(20), || {
        let ok = |u: &str, s: &str| hub.read(u).is_some_and(|r| String::from_utf8_lossy(&r.stream()).contains(s));
        !hub.needs_rebase(&uq) && !hub.needs_rebase(&uf) && ok(&uq, "quiet-ok") && ok(&uf, "flood-ok")
    });
    assert!(!hub.session_failed(&uq) && !hub.session_failed(&uf));
}

/// Cost of persistence on a printing session: the same burst with and without a key (reported, loosely bounded).
#[test]
fn scrollback_burst_cost_with_and_without_a_key() {
    let burst = r#"i=0; while [ $i -lt 20 ]; do yes 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef | head -c 400000; i=$((i+1)); done; echo BURST-END; sleep 600"#;
    let mut took = Vec::new();
    for no_key in [true, false] {
        let (b, _p, m, mut app) = start(&format!("sb-burst-{no_key}"), muyad::TestHooks { no_scrollback_key: no_key, ..Default::default() });
        m.scrollback_hub().unwrap().wait_key(Duration::from_secs(5));
        let t0 = std::time::Instant::now();
        let (id, _) = app.spawn(&["/bin/sh", "-c", burst], &b.work());
        wait_until("burst printed", Duration::from_secs(120), || text(&m, id).contains("BURST-END"));
        took.push(t0.elapsed());
    }
    eprintln!("8 MB burst: without key {:?}, with key {:?}", took[0], took[1]);
    assert!(took[1] < took[0] * 3 + Duration::from_secs(5), "persistence slows output too much: {took:?}");
}

/// D7 / D19: an idle replacement is planned, not a loss: a session that exited seconds before it stays `exited`
/// and nothing is pending (else the restore would bring back a shell the operator just ended).
#[test]
fn registry_idle_replacement_does_not_restore_exited_sessions() {
    let b = Bundle::new("reg-idle");
    let old = Ptyd::start(&b.old, &b.sock, &[]);
    let launchd = relaunch_on_exit(old, &b.new, &b.sock);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, _) = app.spawn(&["/bin/sh", "-c", "exit 3"], &b.work());
    wait_until("session exits", Duration::from_secs(10), || m.sessions().iter().any(|s| s.id == id && s.exited == Some(3)));
    let uuid = uuid_of(&m, id);
    wait_until("exit recorded", Duration::from_secs(5), || m.registry().unwrap().get(&uuid).is_some_and(|e| e.state == muyad::registry::State::Exited));
    let run = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    wait_until("ptyd.replace_job", Duration::from_secs(10), || {
        app.pump(Duration::from_millis(20));
        !events_named(&app, "ptyd.replace_job").is_empty()
    });
    let _new = launchd.join().unwrap();
    assert!(app.rpc("ptyd.job_replaced", "{}").is_ok());
    assert_eq!(run.join().unwrap(), Some("replaced"));
    let rec = m.last_reconciled().expect("the re-link reconciled");
    assert!(rec.pending.is_empty(), "nothing pending after a planned replacement: {rec:?}");
    assert_eq!(m.registry().unwrap().get(&uuid).unwrap().state, muyad::registry::State::Exited);
    let latch: serde_json::Value = std::fs::read(b.state.join(muyad::handoff::ATTEMPTS_FILE)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
    assert_eq!(latch["deaths"].as_array().map_or(0, Vec::len), 0, "an idle replacement is not a D19 death: {latch}");
}

/// The production order (`main.rs`): offline, state dir, persistence, then the first link to a ptyd that already
/// holds a session with stored output. The entry stays `live`, nothing is pending, and the stored output continues.
#[test]
fn scrollback_restart_in_production_order_keeps_and_extends_output() {
    let (b, _p, m1, mut app) = start("sb-restart", Default::default());
    let hub1 = m1.scrollback_hub().unwrap();
    hub1.wait_key(Duration::from_secs(5));
    let (id, _) = app.spawn(&["/bin/sh", "-c", "echo OLD-$((40+2)); read x; echo NEW-$x; sleep 600"], &b.work());
    let uuid = uuid_of(&m1, id);
    let has = |hub: &muyad::scrollback_host::Hub, s: &str| hub.read(&uuid).is_some_and(|r| String::from_utf8_lossy(&r.stream()).contains(s));
    wait_until("old output stored", Duration::from_secs(15), || has(&hub1, "OLD-42"));
    drop(app);
    drop(m1);

    let m2 = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m2.set_state_dir(&b.state);
    m2.set_sibling_ptyd(&b.new);
    m2.set_claude_ids(|_| Default::default());
    m2.set_on_link_lost(|_| {});
    m2.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(std::sync::Arc::downgrade(&m2)));
    m2.start_persistence();
    m2.ensure_link().unwrap();
    let rec = m2.last_reconciled().unwrap();
    assert!(rec.pending.is_empty(), "{rec:?}");
    assert_eq!(m2.registry().unwrap().get(&uuid).unwrap().state, muyad::registry::State::Live);
    let hub2 = m2.scrollback_hub().unwrap();
    assert_eq!(hub2.wait_key(Duration::from_secs(5)), muyad::scrollback_host::KeyState::Ready, "the same key file is reused");
    let mut app2 = App::connect(&m2, muya_proto::PROTO_MINOR);
    wait_until("re-adopted", Duration::from_secs(10), || text(&m2, id).contains("OLD-42"));
    app2.input(id, b"7\n");
    wait_until("old and new output stored", Duration::from_secs(15), || has(&hub2, "OLD-42") && has(&hub2, "NEW-7"));
}

/// L4: the state dir holds resume facts and the dev scrollback key. A dir open to others is narrowed to `0700`; a
/// symlink or a non-directory is refused, and that muyad keeps no registry rather than one in a planted place.
#[test]
fn registry_state_dir_must_be_a_private_directory_of_this_user() {
    let t = tempfile::tempdir().unwrap();
    let open = t.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let m = muyad::Muyad::offline(&t.path().join("none.sock"), "0.1.0+5.0.99");
    m.set_state_dir(&open);
    assert!(m.registry().is_some());
    assert_eq!(std::fs::metadata(&open).unwrap().permissions().mode() & 0o777, 0o700, "narrowed");
    let link = t.path().join("link");
    std::os::unix::fs::symlink(&open, &link).unwrap();
    let m = muyad::Muyad::offline(&t.path().join("none.sock"), "0.1.0+5.0.99");
    m.set_state_dir(&link);
    assert!(m.registry().is_none(), "a symlinked state dir is refused");
    let file = t.path().join("file");
    std::fs::write(&file, b"").unwrap();
    let m = muyad::Muyad::offline(&t.path().join("none.sock"), "0.1.0+5.0.99");
    m.set_state_dir(&file);
    assert!(m.registry().is_none());
}
