//! PRD update-keeps-sessions §2.1 idle replacement (D7), muyad side of AC12: `Upgrade` to an idle ptyd, one
//! `ptyd.replace_job`, the spawn gate (ack + re-link, or 10 s), abandonment, once per image pair, `job_stale`.

mod common;

use common::*;
use muya_proto::{Control, ErrorCode};
use std::time::{Duration, Instant};

const SH: &str = "/bin/sh";

fn exited_session(app: &mut App, m: &muyad::Muyad, b: &Bundle) -> u64 {
    let (id, _) = app.spawn(&[SH, "-c", "exit 3"], &b.work());
    wait_until("session exits", Duration::from_secs(10), || m.sessions().iter().any(|s| s.id == id && s.exited == Some(3)));
    id
}

/// AC12: idle ptyd replaced; an exited-but-open session does not block; exactly one `ptyd.replace_job`; a spawn made
/// during the exchange completes only after the ack and the re-link to the sibling; once per pair.
#[test]
fn handoff_idle_replaces_an_idle_ptyd_once_per_pair() {
    let b = Bundle::new("idle");
    let old = Ptyd::start(&b.old, &b.sock, &[]);
    let old_pid = old.pid();
    let launchd = relaunch_on_exit(old, &b.new, &b.sock);
    let (m, lost) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    exited_session(&mut app, &m, &b);
    let run = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    let t = Instant::now();
    wait_until("ptyd.replace_job", Duration::from_secs(10), || {
        app.pump(Duration::from_millis(20));
        !events_named(&app, "ptyd.replace_job").is_empty()
    });
    // A spawn during the exchange waits at the gate (on a second connection: this one must stay free for the ack).
    let mut other = App::connect(&m, muya_proto::PROTO_MINOR);
    other.send(Control::Spawn { argv: vec![SH.into()], cwd: b.work(), env: vec![], cols: 80, rows: 24, uuid: None });
    assert!(other.control(Duration::from_millis(700), |c| matches!(c, Control::Spawned { .. } | Control::Error { .. }).then_some(())).is_none(), "spawn waits for the gate");
    let new = launchd.join().unwrap();
    assert!(app.rpc("ptyd.job_replaced", "{}").is_ok());
    let spawned = other.control(Duration::from_secs(10), |c| match c {
        Control::Spawned { id, pid } => Some((*id, *pid)),
        Control::Error { message, .. } => panic!("spawn after the gate: {message}"),
        _ => None,
    });
    assert!(spawned.is_some(), "spawn succeeds after the ack and the re-link");
    assert_eq!(run.join().unwrap(), Some("replaced"));
    assert!(t.elapsed() < Duration::from_secs(10));
    app.pump(Duration::from_millis(200));
    let ev = events_named(&app, "ptyd.replace_job");
    assert_eq!(ev.len(), 1, "once per pair: {ev:?}");
    assert_eq!(ev[0]["reason"], "idle");
    assert_eq!(m.replace_jobs_sent(), 1);
    assert_ne!(new.pid(), old_pid);
    assert_eq!(m.ptyd_pid(), Some(new.pid()));
    assert_eq!(pid_path(new.pid()).unwrap(), b.new, "idle ptyd replaced");
    assert!(lost.lock().unwrap().is_empty());
    assert_eq!(m.evaluate(), Some("current"));
    let pair = latch(&b)["attempts"].as_array().unwrap().iter().find(|r| r["kind"] == "idle").unwrap()["pair"].clone();
    drop(new);
    drop(app);
    drop(other);

    // The same image pair again (the stand-in brought the old copy back): no second idle replacement; a 1.4 ptyd
    // is handed off instead.
    let again = Ptyd::start(&b.old, &b.sock, &[]);
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    let _app2 = App::connect(&m2, muya_proto::PROTO_MINOR);
    assert_eq!(serde_json::Value::String(m2.handoff_pair().unwrap()), pair);
    assert_handoff_ok(&m2);
    assert_eq!(m2.replace_jobs_sent(), 0, "once per pair");
    assert_eq!(pid_path(again.pid()).unwrap(), b.new);
}

/// AC12 "gate times out": without the ack the waiting spawn gets `PtydUnavailable` (NotApproved) after 10 s.
#[test]
fn handoff_idle_gate_times_out_without_the_ack() {
    let b = Bundle::new("idle-timeout");
    let old = Ptyd::start(&b.old, &b.sock, &[]);
    let launchd = relaunch_on_exit(old, &b.new, &b.sock);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let run = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    wait_until("ptyd.replace_job", Duration::from_secs(10), || {
        app.pump(Duration::from_millis(20));
        !events_named(&app, "ptyd.replace_job").is_empty()
    });
    let t = Instant::now();
    app.send(Control::Spawn { argv: vec![SH.into()], cwd: b.work(), env: vec![], cols: 80, rows: 24, uuid: None });
    let code = app.control(Duration::from_secs(15), |c| match c {
        Control::Error { code, .. } => Some(code.clone()),
        Control::Spawned { .. } => panic!("spawned without the ack"),
        _ => None,
    });
    assert_eq!(code, Some(ErrorCode::NotApproved), "gate times out");
    assert!(t.elapsed() >= Duration::from_secs(5), "{:?}", t.elapsed());
    assert_eq!(run.join().unwrap(), Some("replace_timed_out"));
    let _new = launchd.join().unwrap();
    // The gate is open again afterwards.
    app.spawn(&[SH], &b.work());
}

/// AC12 "exchange abandoned on new session": a session opened between the decision and the gate stops it.
#[test]
fn handoff_idle_exchange_is_abandoned_when_a_session_appears() {
    let b = Bundle::new("idle-abandon");
    let old = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    m.set_test_hooks(muyad::TestHooks { idle_gate_pause: Duration::from_millis(1500), ..Default::default() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let run = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    std::thread::sleep(Duration::from_millis(300));
    let (_, spid) = app.spawn(&[SH], &b.work());
    assert_eq!(run.join().unwrap(), Some("abandoned"));
    assert_eq!(m.replace_jobs_sent(), 0);
    assert_eq!(m.ptyd_pid(), Some(old.pid()));
    assert!(alive(spid), "nothing was ended");
    assert!(latch(&b)["attempts"].as_array().is_none_or(|a| a.iter().all(|r| r["kind"] != "idle")), "an abandoned exchange uses up nothing");
}

/// §2.1 `ptyd.request_replace { reason: "job_stale" }`: started only with zero sessions, also for the sibling image.
#[test]
fn handoff_idle_request_replace_for_a_stale_job() {
    let b = Bundle::new("idle-stale");
    let cur = Ptyd::start(&b.new, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    assert_eq!(m.evaluate(), Some("current"));
    let (sid, _) = app.spawn(&[SH], &b.work());
    assert_eq!(app.rpc("ptyd.request_replace", r#"{"reason":"job_stale"}"#).unwrap()["started"], false, "never with a session");
    assert!(app.rpc("ptyd.request_replace", r#"{"reason":"other"}"#).is_err());
    app.send(Control::Close { id: sid });
    app.control(Duration::from_secs(5), |c| matches!(c, Control::Ok).then_some(())).unwrap();
    let launchd = relaunch_on_exit(cur, &b.new, &b.sock);
    assert_eq!(app.rpc("ptyd.request_replace", r#"{"reason":"job_stale"}"#).unwrap()["started"], true);
    let run = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    wait_until("ptyd.replace_job", Duration::from_secs(10), || {
        app.pump(Duration::from_millis(20));
        !events_named(&app, "ptyd.replace_job").is_empty()
    });
    let new = launchd.join().unwrap();
    app.rpc("ptyd.job_replaced", "{}").unwrap();
    assert_eq!(run.join().unwrap(), Some("replaced"));
    assert_eq!(events_named(&app, "ptyd.replace_job")[0]["reason"], "job_stale");
    assert_eq!(m.ptyd_pid(), Some(new.pid()));
    assert!(app.rpc("ptyd.job_replaced", "{}").is_err(), "an ack outside an exchange is refused");
}
