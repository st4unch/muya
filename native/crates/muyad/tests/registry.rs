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

// ---- Phase 3: uuid adoption for a pre-1.4 ptyd (P3.5), link facts on the wire, scrollback GC (P3.4) ---------------

const PRE: &str = "22222222-3333-4444-8555-666666666666";
/// Two ptyd processes (pid, start time µs): the same ptyd ids and pids recur across them.
const PTYD_A: (i32, u64) = (9001, 1_700_000_000_000_000);
const PTYD_B: (i32, u64) = (9002, 1_700_000_100_000_000);

fn unnamed(id: u64, pid: i32, started: Option<u64>, exited: bool) -> muyad::registry::Unnamed {
    muyad::registry::Unnamed { id, pid, pid_started: started, cwd: "/w".into(), exited }
}

/// P3.5: a session a pre-1.4 ptyd lists without a uuid gets the uuid of the entry with the same (id, pid, start time),
/// across a muyad restart; once exited (start time no longer readable) it still keeps it by (id, pid).
#[test]
fn registry_adopts_pre_1_4_session_by_id_pid_and_start_time() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_A));
    r.on_spawn_started(PRE, 3, 4242, Some(1_700_000_000_000_001), "/w");
    drop(r);
    let r = muyad::registry::Registry::load(d.path());
    assert_eq!(r.adopt(&[unnamed(3, 4242, Some(1_700_000_000_000_001), false)], &[]), vec![Some(PRE.to_string())]);
    assert_eq!(r.entries().len(), 1, "matched, nothing minted");
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_A));
    assert_eq!(r.adopt(&[unnamed(3, 4242, None, true)], &[]), vec![Some(PRE.to_string())]);
    assert_eq!(r.get(PRE).unwrap().state, muyad::registry::State::Exited);
    // A uuid ptyd listed itself is never handed to an unnamed session.
    let r = muyad::registry::Registry::load(d.path());
    assert_ne!(r.adopt(&[unnamed(3, 4242, None, true)], &[PRE.to_string()]), vec![Some(PRE.to_string())]);
}

/// P3.5: no entry -> a uuid is minted and recorded, so the next muyad finds the same one.
#[test]
fn registry_adopts_pre_1_4_session_mints_and_records_a_uuid() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    let got = r.adopt(&[unnamed(1, 4243, Some(77), false), unnamed(2, 4244, Some(78), false)], &[]);
    let (a, b) = (got[0].clone().unwrap(), got[1].clone().unwrap());
    assert!(muya_proto::is_uuid(&a) && muya_proto::is_uuid(&b) && a != b);
    drop(r);
    let r = muyad::registry::Registry::load(d.path());
    assert_eq!(r.get(&a).unwrap().pid_started, Some(77), "recorded on disk with its start time");
    assert_eq!(r.adopt(&[unnamed(2, 4244, Some(78), false), unnamed(1, 4243, Some(77), false)], &[]), vec![Some(b), Some(a)]);
    assert_eq!(r.entries().len(), 2);
}

/// P3.5: ptyd ids restart at 1 and pids are reused; another start time is another process: a new uuid, and the stale
/// entry no longer names that id/pid.
#[test]
fn registry_adopts_pre_1_4_reused_pid_with_a_new_start_time_gets_a_new_uuid() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    r.on_spawn_started(PRE, 1, 4245, Some(100), "/w");
    let got = r.adopt(&[unnamed(1, 4245, Some(200), false)], &[]).remove(0).unwrap();
    assert_ne!(got, PRE);
    assert!(r.get(PRE).is_none(), "L2: the superseded live entry does not stay behind without an id");
    assert_eq!(r.adopt(&[unnamed(1, 4245, Some(200), false)], &[]), vec![Some(got)], "the new one is stable");
}

/// D7 + P3.5: a 1.3 ptyd is never reconciled, so the first 1.4 link after its idle replacement is this muyad's first
/// judgement; the sessions the user ended under 1.3 must still stay exited, not come back.
#[test]
fn registry_adopts_pre_1_4_exited_session_is_not_restored_after_idle_replacement() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_A));
    r.on_spawn_started(PRE, 2, 4247, Some(5), "/w");
    assert_eq!(r.adopt(&[unnamed(2, 4247, None, true)], &[]), vec![Some(PRE.to_string())]);
    let rec = r.reconcile(&[], Some(muyad::registry::LinkEnd::Planned));
    assert!(rec.pending.is_empty() && rec.not_restored.is_empty(), "{rec:?}");
    assert_eq!(r.get(PRE).unwrap().state, muyad::registry::State::Exited);
}

/// P3.5: with a newer-schema registry nothing is recorded, so no uuid is handed out (it would change at every start).
#[test]
fn registry_adopts_pre_1_4_nothing_on_an_unreadable_registry() {
    let d = tempfile::tempdir().unwrap();
    let future = br#"{"schema":2,"sessions":[]}"#;
    std::fs::write(d.path().join(muyad::registry::REGISTRY_FILE), future).unwrap();
    let r = muyad::registry::Registry::load(d.path());
    assert_eq!(r.adopt(&[unnamed(1, 4246, Some(1), false)], &[]), vec![None]);
    assert_eq!(std::fs::read(d.path().join(muyad::registry::REGISTRY_FILE)).unwrap(), future);
}

/// A stand-in ptyd that speaks `minor`, lists `sessions` (without uuids) and answers their attach.
struct ListingPtyd {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sock: std::path::PathBuf,
}

impl ListingPtyd {
    fn start(sock: &Path, minor: u16, sessions: Vec<muya_proto::SessionInfo>) -> Self {
        Self::start_slow(sock, minor, sessions, Duration::ZERO)
    }

    /// `attach_delay` holds each attach answer, so a test can look at muyad between hello and the end of adoption.
    fn start_slow(sock: &Path, minor: u16, sessions: Vec<muya_proto::SessionInfo>, attach_delay: Duration) -> Self {
        use muya_proto::{Decoder, Frame};
        use std::io::{Read, Write};
        let _ = std::fs::remove_file(sock);
        let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            while !s2.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok((s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                let sessions = sessions.clone();
                std::thread::spawn(move || {
                    let (mut w, mut r) = (s.try_clone().unwrap(), s);
                    let (mut dec, mut buf) = (Decoder::default(), [0u8; 65536]);
                    loop {
                        match r.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => dec.push(&buf[..n]),
                        }
                        while let Ok(Some(f)) = dec.next_frame() {
                            let Frame::Control(c) = f else { continue };
                            let reply = match c {
                                Control::Hello { .. } => Control::Welcome { major: muya_proto::PROTO_MAJOR, minor, server_build: "0.1.0+5.0.12".into() },
                                Control::List => Control::Sessions { sessions: sessions.clone() },
                                Control::Attach { id } => {
                                    std::thread::sleep(attach_delay);
                                    Control::Attached { id, start_seq: 0, end_seq: 0, modes: String::new() }
                                }
                                _ => Control::Ok,
                            };
                            let _ = w.write_all(&Frame::Control(reply).encode());
                        }
                    }
                });
            }
        });
        Self { stop, sock: sock.to_owned() }
    }
}

impl Drop for ListingPtyd {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn listed(id: u64, pid: i32) -> muya_proto::SessionInfo {
    muya_proto::SessionInfo { id, pid, cols: 80, rows: 24, end_seq: 0, exited: None, cwd: "/w".into(), uuid: None }
}

/// P3.5 + D7 on a real link: a 1.3 ptyd's running session gets its recorded uuid in `list`, a muyad restart finds the
/// same one, and nothing is ever judged "not held" (no second restore). The same uuid-less listing on a 1.4 stand-in
/// is adopted before the judgement, so its entry stays live instead of pending.
#[test]
fn registry_adopts_pre_1_4_session_and_never_restores_it_twice() {
    struct Reap(std::process::Child);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = Reap(std::process::Command::new("/bin/sleep").arg("600").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
    let pid = child.0.id() as i32;
    let started = muyad::registry::pid_start_time(pid).expect("start time of a child is readable");
    for minor in [3u16, muya_proto::MINOR_HANDOFF] {
        let b = Bundle::new(&format!("adopt-minor{minor}"));
        let doc = serde_json::json!({ "schema": 1, "sessions": [
            { "uuid": PRE, "id": 5, "pid": pid, "pid_started": started, "cwd": "/w", "kind": "shell", "state": "live" },
        ] });
        std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), doc.to_string()).unwrap();
        let _fake = ListingPtyd::start(&b.sock, minor, vec![listed(5, pid)]);
        for round in 0..2 {
            let (m, _) = b.muyad_on_fake();
            assert_eq!(uuid_of(&m, 5), PRE, "minor {minor} round {round}: list carries the recorded uuid");
            let r = m.registry().unwrap();
            assert_eq!(r.entries().len(), 1, "minor {minor}: nothing minted beside it");
            assert_eq!(r.get(PRE).unwrap().state, muyad::registry::State::Live, "minor {minor}: held, not pending");
            assert_eq!(r.counts().2, 0, "minor {minor}: nothing pending restore");
            let w = m.registry_wire();
            assert_eq!((w["ptyd_linked"].as_bool(), w["unadopted"].as_u64()), (Some(true), Some(0)), "minor {minor}: {w}");
        }
    }
    drop(child);
}

/// `sessions.registry` link facts: linked only after list and adoption; uuid-less live sessions are counted when the
/// registry cannot record them; a muyad without a registry reads as unreadable and unlinked.
#[test]
fn registry_wire_reports_ptyd_linked_and_unadopted() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    let w = r.wire_with(true, 2);
    assert_eq!((w["ptyd_linked"].as_bool(), w["unadopted"].as_u64(), w["schema"].as_u64()), (Some(true), Some(2), Some(1)));
    assert!(w.get("unreadable").is_some() && w.get("stale").is_some() && w["sessions"].is_array(), "earlier fields kept");
    assert_eq!(r.wire()["ptyd_linked"], false);

    let t = tempfile::tempdir().unwrap();
    let m = muyad::Muyad::offline(&t.path().join("none.sock"), "0.1.0+5.0.99");
    let w = m.registry_wire();
    assert_eq!((w["unreadable"].as_bool(), w["ptyd_linked"].as_bool()), (Some(true), Some(false)), "no registry: not ready");

    let b = Bundle::new("wire-unadopted");
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), br#"{"schema":2,"sessions":[]}"#).unwrap();
    let _fake = ListingPtyd::start(&b.sock, 3, vec![listed(1, std::process::id() as i32)]);
    let (m, _) = b.muyad_on_fake();
    let w = m.registry_wire();
    assert_eq!((w["unreadable"].as_bool(), w["ptyd_linked"].as_bool(), w["unadopted"].as_u64()), (Some(true), Some(true), Some(1)), "{w}");
}

fn seed_scrollback(state: &Path, names: &[&str]) {
    let dir = state.join(muya_core::scrollback::DIR_NAME);
    std::fs::create_dir_all(&dir).unwrap();
    for n in names {
        std::fs::write(dir.join(n), b"ciphertext").unwrap();
    }
}

fn scrollback_names(state: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(state.join(muya_core::scrollback::DIR_NAME)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

const SB_LIVE: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
const SB_PENDING: &str = "11111111-2222-4333-8444-555555555555";
const SB_ORPHAN: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

/// P3.4 daemon half: a `<uuid>.bin` no entry names is deleted; files of entries in any state and files that are not
/// session files stay.
#[test]
fn scrollback_gc_deletes_orphans_and_keeps_known() {
    let d = tempfile::tempdir().unwrap();
    let doc = serde_json::json!({ "schema": 1, "sessions": [
        { "uuid": SB_LIVE, "cwd": "/w", "state": "live" },
        { "uuid": SB_PENDING, "cwd": "/w", "state": "pending_restore" },
    ] });
    std::fs::write(d.path().join(muyad::registry::REGISTRY_FILE), doc.to_string()).unwrap();
    let orphan = format!("{SB_ORPHAN}.bin");
    let (live, pending) = (format!("{SB_LIVE}.bin"), format!("{SB_PENDING}.bin"));
    seed_scrollback(d.path(), &[&live, &pending, &orphan, "not-a-uuid.bin", "notes.txt"]);
    assert_eq!(muyad::scrollback_host::gc_orphans(d.path(), &Default::default()), muyad::scrollback_host::Gc::Deleted(vec![SB_ORPHAN.to_string()]));
    let mut want = vec![live, pending, "not-a-uuid.bin".to_string(), "notes.txt".to_string()];
    want.sort();
    assert_eq!(scrollback_names(d.path()), want);
}

/// P3.4: a missing, unparsable or other-schema registry judges nothing: every file stays, the registry byte-identical.
#[test]
fn scrollback_gc_leaves_everything_when_the_registry_is_unreadable() {
    let orphan = format!("{SB_ORPHAN}.bin");
    let cases: [(&str, Option<&[u8]>); 4] = [
        ("missing", None),
        ("corrupt", Some(b"{not json")),
        ("higher schema", Some(br#"{"schema":2,"sessions":[]}"#)),
        ("schema 0", Some(br#"{"schema":0,"sessions":[]}"#)),
    ];
    for (what, body) in cases {
        let d = tempfile::tempdir().unwrap();
        let reg = d.path().join(muyad::registry::REGISTRY_FILE);
        if let Some(b) = body {
            std::fs::write(&reg, b).unwrap();
        }
        seed_scrollback(d.path(), &[&orphan]);
        assert_eq!(muyad::scrollback_host::gc_orphans(d.path(), &Default::default()), muyad::scrollback_host::Gc::Skipped, "{what}");
        assert_eq!(scrollback_names(d.path()), vec![orphan.clone()], "{what}");
        assert_eq!(std::fs::read(&reg).ok().as_deref(), body, "{what}: registry untouched");
    }
}

/// `ptyd_linked` is the app's "adoption finished" signal (P3.3): while a link is up but its list and attach are not done
/// it must read false, or a migration could run against a half-adopted session table.
#[test]
fn registry_wire_is_not_linked_before_adoption_finishes() {
    let b = Bundle::new("wire-window");
    let _fake = ListingPtyd::start_slow(&b.sock, 3, vec![listed(1, std::process::id() as i32)], Duration::from_millis(1500));
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    let m2 = m.clone();
    let linking = std::thread::spawn(move || m2.ensure_link().is_ok());
    let mut seen_window = false;
    let mut up_since = None;
    while !linking.is_finished() {
        // Sampled only well inside the held attach (1.5 s), so a link that just finished cannot be mistaken.
        if m.is_linked() && up_since.get_or_insert_with(std::time::Instant::now).elapsed() < Duration::from_millis(900) {
            assert_eq!(m.registry_wire()["ptyd_linked"], false, "linked before adoption finished");
            seen_window = true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(linking.join().unwrap(), "linked");
    assert!(seen_window, "the window between hello and the end of adoption was observed");
    assert_eq!(m.registry_wire()["ptyd_linked"], true);
}

/// Production order (`main.rs`) up to the first link: offline, state dir, test hooks, persistence.
fn muyad_before_link(b: &Bundle) -> std::sync::Arc<muyad::Muyad> {
    let m = muyad::Muyad::offline(&b.sock, "0.1.0+5.0.99");
    m.set_state_dir(&b.state);
    m.set_test_hooks(muyad::TestHooks { no_scrollback_key: true, ..Default::default() });
    m.set_sibling_ptyd(&b.new);
    m.set_claude_ids(|_| Default::default());
    m.set_on_link_lost(|_| {});
    m.start_persistence();
    m
}

/// P3.4 + M1: nothing is collected before ptyd has said what it holds; a muyad that never links deletes nothing.
#[test]
fn scrollback_gc_waits_for_the_first_link() {
    let b = Bundle::new("sb-gc-nolink");
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), br#"{"schema":1,"sessions":[]}"#).unwrap();
    let orphan = format!("{SB_ORPHAN}.bin");
    seed_scrollback(&b.state, &[&orphan]);
    let m = muyad_before_link(&b);
    assert!(m.ensure_link().is_err(), "no ptyd listens");
    assert_eq!(m.scrollback_gc(), None);
    assert_eq!(scrollback_names(&b.state), vec![orphan.clone()], "no link, nothing judged");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    wait_until("linked", Duration::from_secs(10), || m.ensure_link().is_ok());
    assert_eq!(m.scrollback_gc(), Some(muyad::scrollback_host::Gc::Deleted(vec![SB_ORPHAN.to_string()])));
    assert!(scrollback_names(&b.state).is_empty(), "a true orphan still goes after the link");
}

/// M1: ptyd still holds a session the registry file lost (a failed write before muyad exited, or an older copy put
/// back). Its stored output survives the next start; a true orphan beside it is still collected.
#[test]
fn scrollback_gc_keeps_the_file_of_a_session_ptyd_holds_but_the_registry_lost() {
    let (b, _p, m1, mut app) = start("sb-gc-held", muyad::TestHooks { no_scrollback_key: true, ..Default::default() });
    let (id, _) = app.spawn(&["/bin/sh", "-c", "sleep 600"], &b.work());
    let uuid = uuid_of(&m1, id);
    drop(app);
    drop(m1);
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), br#"{"schema":1,"sessions":[]}"#).unwrap();
    let (held, orphan) = (format!("{uuid}.bin"), format!("{SB_ORPHAN}.bin"));
    seed_scrollback(&b.state, &[&held, &orphan]);

    let m2 = muyad_before_link(&b);
    assert_eq!(scrollback_names(&b.state).len(), 2, "persistence start judges nothing");
    m2.ensure_link().unwrap();
    assert_eq!(m2.scrollback_gc(), Some(muyad::scrollback_host::Gc::Deleted(vec![SB_ORPHAN.to_string()])));
    let kept = std::fs::read(b.state.join(muya_core::scrollback::DIR_NAME).join(&held));
    assert_eq!(kept.ok().as_deref(), Some(&b"ciphertext"[..]), "the held session keeps its stored output");
    assert_eq!(m2.registry().unwrap().get(&uuid).unwrap().state, muyad::registry::State::Live);
}

/// M1: a registry not loaded from a same-schema file (missing, corrupt, newer) or a stale one judges nothing, even
/// after a link.
#[test]
fn scrollback_gc_skips_after_a_link_without_a_trustworthy_registry() {
    let orphan = format!("{SB_ORPHAN}.bin");
    let cases: [(&str, Option<&[u8]>, bool); 4] = [
        ("missing", None, false),
        ("corrupt", Some(b"{not json"), false),
        ("higher schema", Some(br#"{"schema":2,"sessions":[]}"#), false),
        ("stale", Some(br#"{"schema":1,"sessions":[]}"#), true),
    ];
    for (what, body, stale) in cases {
        let b = Bundle::new(&format!("sb-gc-skip-{}", what.replace(' ', "-")));
        if let Some(body) = body {
            std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), body).unwrap();
        }
        seed_scrollback(&b.state, &[&orphan]);
        let m = muyad_before_link(&b);
        if stale {
            let r = m.registry().unwrap();
            r.set_fault(Some(muyad::registry::Fault::Enospc));
            r.on_spawn_started(SB_LIVE, 1, 1, None, "/w");
            assert!(r.stale(), "{what}");
        }
        let _p = Ptyd::start(&b.new, &b.sock, &[]);
        wait_until("linked", Duration::from_secs(10), || m.ensure_link().is_ok());
        assert_eq!(m.scrollback_gc(), Some(muyad::scrollback_host::Gc::Skipped), "{what}");
        assert_eq!(scrollback_names(&b.state), vec![orphan.clone()], "{what}");
    }
}

/// L4: another process holding the registry lock does not stall the start: the GC is skipped and nothing deleted.
#[test]
fn scrollback_gc_does_not_wait_for_a_held_registry_lock() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(muyad::registry::REGISTRY_FILE), br#"{"schema":1,"sessions":[]}"#).unwrap();
    let orphan = format!("{SB_ORPHAN}.bin");
    seed_scrollback(d.path(), &[&orphan]);
    let lock = muya_core::scrollback::lock_file(&d.path().join(muyad::registry::REGISTRY_LOCK_FILE)).unwrap();
    let dir = d.path().to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(muyad::scrollback_host::gc_orphans(&dir, &Default::default()));
    });
    let got = rx.recv_timeout(Duration::from_secs(3));
    drop(lock);
    assert_eq!(got.ok(), Some(muyad::scrollback_host::Gc::Busy), "returns at once instead of waiting for the lock");
    assert_eq!(scrollback_names(d.path()), vec![orphan]);
}

/// L1: ptyd ids restart at 1 in each ptyd process and pids are reused. An exited session of a dead ptyd must not hand
/// its uuid to a session of another ptyd with the same (id, pid); within the same ptyd it keeps it.
#[test]
fn registry_adopts_exited_session_only_within_the_same_ptyd() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_A));
    r.on_spawn_started(PRE, 4, 4250, Some(10), "/w");
    r.set_ptyd_instance(Some(PTYD_B));
    let got = r.adopt(&[unnamed(4, 4250, None, true)], &[]).remove(0).unwrap();
    assert_ne!(got, PRE, "another ptyd process: a new uuid");
    r.set_ptyd_instance(None);
    assert_ne!(r.adopt(&[unnamed(4, 4250, None, true)], &[]), vec![Some(got)], "unknown ptyd: never matched");
}

/// L1 on a real link: the registry names an exited session of a dead ptyd process with the same (id, pid) the linked
/// 1.3 ptyd lists; it gets a new uuid. The control entry, stamped with the linked ptyd's own process, keeps its uuid.
#[test]
fn registry_adopts_exited_session_of_a_dead_ptyd_gets_a_new_uuid_on_a_link() {
    let me = std::process::id() as i32;
    let here = (me, muyad::registry::pid_start_time(me).expect("own start time"));
    for (what, stamp, keeps) in [("dead ptyd", PTYD_A, false), ("same ptyd", here, true)] {
        let b = Bundle::new(&format!("adopt-l1-{}", what.replace(' ', "-")));
        let doc = serde_json::json!({ "schema": 1, "sessions": [
            { "uuid": PRE, "id": 7, "pid": 4251, "ptyd_pid": stamp.0, "ptyd_started": stamp.1, "cwd": "/w", "kind": "shell", "state": "exited", "exited_at": 1 },
        ] });
        std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), doc.to_string()).unwrap();
        let mut s = listed(7, 4251);
        s.exited = Some(0);
        let _fake = ListingPtyd::start(&b.sock, 3, vec![s]);
        let (m, _) = b.muyad_on_fake();
        assert_eq!(uuid_of(&m, 7) == PRE, keeps, "{what}");
    }
}

/// L2: a live leader whose start time cannot be read (another uid, e.g. `exec sudo -s`) keeps one uuid across muyad
/// restarts on the same ptyd, and no id-less live entry is left that a later 1.4 link would restore as a ghost.
#[test]
fn registry_adopts_live_session_with_unreadable_start_time_keeps_one_uuid() {
    let d = tempfile::tempdir().unwrap();
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_A));
    let first = r.adopt(&[unnamed(6, 4252, None, false)], &[]).remove(0).unwrap();
    drop(r);
    for round in 0..2 {
        let r = muyad::registry::Registry::load(d.path());
        r.set_ptyd_instance(Some(PTYD_A));
        assert_eq!(r.adopt(&[unnamed(6, 4252, None, false)], &[]), vec![Some(first.clone())], "round {round}");
        assert_eq!(r.entries().len(), 1, "round {round}: nothing minted beside it");
    }
    // Another ptyd process: the old entry is superseded and goes, so a later loss judgement cannot restore it.
    let r = muyad::registry::Registry::load(d.path());
    r.set_ptyd_instance(Some(PTYD_B));
    let second = r.adopt(&[unnamed(6, 4252, None, false)], &[]).remove(0).unwrap();
    assert_ne!(second, first);
    assert!(r.entries().iter().all(|e| e.state != muyad::registry::State::Live || e.id.is_some()), "no id-less live entry: {:?}", r.entries());
    let rec = r.reconcile(&[], Some(muyad::registry::LinkEnd::Lost(u64::MAX / 2)));
    assert!(!rec.pending.contains(&first), "the superseded session is not restored: {rec:?}");
}

/// L2 on a real link: a 1.3 ptyd lists a live session whose leader's start time is unreadable; two muyad starts give it
/// the same uuid and leave one entry.
#[test]
fn registry_adopts_unreadable_start_time_on_a_link_keeps_one_uuid() {
    let pid = 1;
    assert_eq!(muyad::registry::pid_start_time(pid), None, "launchd's start time is not readable by this uid");
    let b = Bundle::new("adopt-l2-link");
    std::fs::write(b.state.join(muyad::registry::REGISTRY_FILE), br#"{"schema":1,"sessions":[]}"#).unwrap();
    let _fake = ListingPtyd::start(&b.sock, 3, vec![listed(8, pid)]);
    let (m, _) = b.muyad_on_fake();
    let first = uuid_of(&m, 8);
    drop(m);
    let (m, _) = b.muyad_on_fake();
    assert_eq!(uuid_of(&m, 8), first, "the same uuid after a muyad restart");
    assert_eq!(m.registry().unwrap().entries().len(), 1, "no superseded entry left behind");
}
