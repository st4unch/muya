//! PRD update-keeps-sessions P1.5, muyad side of the live handoff: trigger, cdhash pin, latch, policy seam, kept
//! terminals, held input, rollback. `cargo test -p muyad handoff_` (ptyd copies built with ptyd's `test-hooks`).

mod common;

use common::*;
use muya_proto::{Control, ErrorCode};
use muyad::handoff_policy::Policy;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

const SH: &str = "/bin/sh";
const COUNTER: &str = "i=0; while :; do i=$((i+1)); echo \"c $i\"; sleep 0.01; done";
const FULLSCREEN: &str = "trap 'stty size' WINCH; printf 'full screen\\n'; while :; do sleep 0.05; done";

fn status(m: &muyad::Muyad) -> serde_json::Value {
    m.upgrade_status()
}

/// AC1-AC5 (daemon half), AC2 shape, AC10 (uuid carried): same ptyd pid, new image, same session pids and uuids,
/// contiguous counter, unchanged idle screen, typeable, resize delivered, list never empty, no repaint jiggle.
#[test]
fn handoff_keeps_sessions_same_pid_new_image() {
    let b = Bundle::new("keep");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, lost) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (sh, _) = app.spawn(&[SH], &b.work());
    let (ctr, _) = app.spawn(&[SH, "-c", COUNTER], &b.work());
    let (fs, _) = app.spawn(&[SH, "-c", FULLSCREEN], &b.work());
    wait_until("counter runs", Duration::from_secs(10), || counter_values(&text(&m, ctr)).len() > 20);
    wait_until("full-screen program ready", Duration::from_secs(10), || text(&m, fs).contains("full screen"));
    std::thread::sleep(Duration::from_millis(300));
    let before = m.sessions();
    assert!(before.iter().all(|s| s.uuid.as_deref().is_some_and(muya_proto::is_uuid)), "every session has a minted uuid: {before:?}");
    let sh_text = text(&m, sh);
    let jiggles = text(&m, fs).matches("24 80").count();
    let ctr_before = counter_values(&text(&m, ctr)).last().copied().unwrap();
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.old);

    let stop = Arc::new(AtomicBool::new(false));
    let min_len = Arc::new(AtomicUsize::new(usize::MAX));
    let poll = {
        let (m, stop, min_len) = (m.clone(), stop.clone(), min_len.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                min_len.fetch_min(m.sessions().len(), Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    assert_handoff_ok(&m);
    std::thread::sleep(Duration::from_millis(300));
    stop.store(true, Ordering::SeqCst);
    poll.join().unwrap();

    // AC2: same pid, new image.
    assert_eq!(m.ptyd_pid(), Some(ptyd.pid()));
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.new, "ptyd same pid, new image");
    // AC1 + AC10: the same processes, the same uuids, in ptyd's own list too.
    let Control::Sessions { sessions: listed } = m.request(Control::List).unwrap() else { panic!() };
    for s in &before {
        let after = listed.iter().find(|l| l.id == s.id).expect("listed after the handoff");
        assert_eq!((after.pid, &after.uuid), (s.pid, &s.uuid), "same session pids");
        assert!(alive(s.pid));
    }
    // AC5: muyad never showed an empty list while ptyd was being replaced.
    assert_eq!(min_len.load(Ordering::SeqCst), 3, "list never empty");
    // AC3: contiguous counter, idle screen unchanged, and kept terminals get no repaint jiggle.
    let last = counter_values(&text(&m, ctr)).last().copied().unwrap();
    wait_until("counter continues", Duration::from_secs(10), || counter_values(&text(&m, ctr)).last().is_some_and(|v| *v > last + 30));
    let values = counter_values(&text(&m, ctr));
    assert!(values.len() > 60, "{values:?}");
    assert!(values.windows(2).all(|w| w[1] == w[0] + 1), "no output lost or repeated: {values:?}");
    assert!(values.contains(&ctr_before) && values.contains(&(ctr_before + 1)), "contiguous across the handoff");
    assert_eq!(text(&m, sh), sh_text, "screen unchanged");
    assert_eq!(text(&m, fs).matches("24 80").count(), jiggles, "a kept terminal is not resynced");
    // AC4: typeable and resizable.
    app.input(sh, b"echo typed-$((40+2))\n");
    wait_until("still typeable", Duration::from_secs(10), || text(&m, sh).contains("typed-42"));
    app.send(Control::Resize { id: fs, cols: 100, rows: 30 });
    wait_until("resize delivered", Duration::from_secs(10), || text(&m, fs).contains("30 100"));
    // D19 record, status, and the trigger is quiet now.
    let l = latch(&b);
    assert_eq!(l["attempts"].as_array().unwrap().iter().filter(|r| r["kind"] == "handoff" && r["state"] == "ok").count(), 1, "{l}");
    assert_eq!(status(&m)["ptyd_deferred"], false);
    assert_eq!(m.evaluate(), Some("current"));
    assert_eq!(m.handoffs_sent(), 1);
    assert!(lost.lock().unwrap().is_empty(), "muyad did not give up its link");
}

/// AC7 shape at the daemon level: with the compile-time switch the same check ("new image") fails.
#[test]
fn handoff_control_disabled_keeps_the_old_image() {
    let b = Bundle::new("off");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    m.set_test_hooks(muyad::TestHooks { disable_handoff: true, ..Default::default() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    app.spawn(&[SH], &b.work());
    assert_eq!(m.evaluate(), Some("disabled"));
    assert_eq!(m.handoffs_sent(), 0);
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.old, "control: handoff off keeps the old image");
}

/// AC62 (daemon half): 64 KiB typed while ptyd is paused between `HandoffStarting` and the exec is held, then
/// delivered in order; a frame over `HELD_INPUT_MAX` is refused `Busy` and nothing of it is written.
#[test]
fn handoff_holds_input_and_refuses_oversize() {
    let b = Bundle::new("input");
    let _ptyd = Ptyd::start(&b.old, &b.sock, &[("MUYA_TEST_HANDOFF_PAUSE_MS", "1500")]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (fa, fb) = (b.dir.join("a.bin"), b.dir.join("b.bin"));
    let cat = |f: &std::path::Path| format!("stty raw -echo; echo ready; exec cat > '{}'", f.display());
    let (a, _) = app.spawn(&[SH, "-c", &cat(&fa)], &b.work());
    let (bb, _) = app.spawn(&[SH, "-c", &cat(&fb)], &b.work());
    wait_until("cats ready", Duration::from_secs(10), || text(&m, a).contains("ready") && text(&m, bb).contains("ready"));
    let data: Vec<u8> = (0..64 * 1024u32).map(|i| if i % 64 == 63 { b'\n' } else { b'a' + (i * 7 % 26) as u8 }).collect();

    let h = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    wait_until("handoff under way", Duration::from_secs(10), || m.phase() == muyad::Phase::Handoff);
    for chunk in data.chunks(4096) {
        app.input(a, chunk);
    }
    app.send(Control::Paste { id: bb, text: "x".repeat(muyad::handoff::HELD_INPUT_MAX + 1) });
    let busy = app.control(Duration::from_secs(10), |c| match c {
        Control::Error { code, .. } => Some(code.clone()),
        Control::Ok => Some(ErrorCode::Internal),
        _ => None,
    });
    assert_eq!(busy, Some(ErrorCode::Busy), "oversized input refused, not cut");
    assert_eq!(m.phase(), muyad::Phase::Handoff, "the input above went in while the handoff was paused");
    assert_eq!(h.join().unwrap(), Some("handoff_ok"));
    app.input(a, b"TAIL");
    wait_until("held input delivered", Duration::from_secs(10), || std::fs::metadata(&fa).map(|x| x.len()).unwrap_or(0) >= data.len() as u64 + 4);
    let got = std::fs::read(&fa).unwrap();
    assert_eq!(got.len(), data.len() + 4);
    assert!(got[..data.len()] == data[..], "input across handoff intact");
    assert_eq!(&got[data.len()..], b"TAIL", "held input goes before later input");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(std::fs::metadata(&fb).unwrap().len(), 0, "the refused paste wrote nothing");
}

/// AC48 (daemon half): the new image dies right after the exec; the stand-in launchd restarts the OLD binary. One
/// `Handoff` for that pair across the failing muyad and three more muyad starts; `ptyd_deferred` / `handoff_failed`.
#[test]
fn handoff_crash_after_exec_latches_one_attempt_per_pair() {
    let b = Bundle::new("crash");
    let first = Ptyd::start(&b.old, &b.sock, &[("MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC", "1")]);
    let first_pid = first.pid();
    let restarted = Arc::new(std::sync::Mutex::new(None::<Ptyd>));
    let launchd = {
        let (old, sock, restarted) = (b.old.clone(), b.sock.clone(), restarted.clone());
        let mut first = first;
        std::thread::spawn(move || {
            let st = first.child.wait().unwrap();
            *restarted.lock().unwrap() = Some(Ptyd::start(&old, &sock, &[]));
            st.code()
        })
    };
    let (m1, lost) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    app.spawn(&[SH], &b.work());
    assert_eq!(m1.evaluate(), Some("handoff_failed"));
    // A refusal before exec leaves the first ptyd running; fail with the reason instead of joining forever.
    let exited = (0..200).any(|_| launchd.is_finished() || { std::thread::sleep(Duration::from_millis(100)); false });
    assert!(exited, "the first ptyd never exited: {}", status(&m1));
    assert_eq!(launchd.join().unwrap(), Some(70), "the new image exited without serving");
    let new_pid = restarted.lock().unwrap().as_ref().unwrap().pid();
    assert_ne!(new_pid, first_pid);
    let mut sent = m1.handoffs_sent();
    for _ in 0..3 {
        let (m, _) = b.muyad("0.1.0+5.0.99");
        assert_eq!(m.ptyd_pid(), Some(new_pid));
        assert_eq!(m.evaluate(), Some("handoff_failed"));
        sent += m.handoffs_sent();
        let st = status(&m);
        assert_eq!((st["ptyd_deferred"].clone(), st["ptyd_deferred_reason"].clone()), (true.into(), "handoff_failed".into()), "deferred after failed handoff");
    }
    assert_eq!(sent, 1, "one handoff attempt per pair");
    assert_eq!(pid_path(new_pid).unwrap(), b.old);
    let l = latch(&b);
    let records: Vec<_> = l["attempts"].as_array().unwrap().iter().filter(|r| r["kind"] == "handoff").collect();
    assert_eq!(records.len(), 1, "{l}");
    assert_eq!(records[0]["state"], "failed");
    let _ = lost;
    // Control: without the record the same muyad start sends a Handoff again (the latch is what stops it).
    std::fs::remove_file(b.state.join(muyad::handoff::ATTEMPTS_FILE)).unwrap();
    let (m5, _) = b.muyad("0.1.0+5.0.99");
    assert_handoff_ok(&m5);
    assert_eq!(m5.handoffs_sent(), 1);
}

/// AC49 (daemon half): real launchd restarts the crashed job from the bundle path, i.e. the NEW image, so nothing is
/// deferred; `upgrade.status` still reports `handoff_failed` after two further muyad starts, read through the rpc.
#[test]
fn handoff_crash_after_exec_relaunched_new_reports_handoff_failed() {
    let b = Bundle::new("crashnew");
    let first = Ptyd::start(&b.old, &b.sock, &[("MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC", "1")]);
    let first_pid = first.pid();
    let restarted = Arc::new(std::sync::Mutex::new(None::<Ptyd>));
    let launchd = {
        let (new, sock, restarted) = (b.new.clone(), b.sock.clone(), restarted.clone());
        let mut first = first;
        std::thread::spawn(move || {
            let st = first.child.wait().unwrap();
            *restarted.lock().unwrap() = Some(Ptyd::start(&new, &sock, &[]));
            st.code()
        })
    };
    let (m1, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    assert_ne!(app.rpc("upgrade.status", "{}").unwrap()["handoff_failed"], true, "control: no attempt yet");
    app.spawn(&[SH], &b.work());
    assert_eq!(m1.evaluate(), Some("handoff_failed"));
    let exited = (0..200).any(|_| launchd.is_finished() || { std::thread::sleep(Duration::from_millis(100)); false });
    assert!(exited, "the first ptyd never exited: {}", status(&m1));
    assert_eq!(launchd.join().unwrap(), Some(70), "the new image exited without serving");
    let new_pid = restarted.lock().unwrap().as_ref().unwrap().pid();
    assert_ne!(new_pid, first_pid);
    let mut sent = m1.handoffs_sent();
    let mut last = None;
    for _ in 0..2 {
        let (m, _) = b.muyad("0.1.0+5.0.99");
        assert_eq!(m.ptyd_pid(), Some(new_pid));
        assert_eq!(m.evaluate(), Some("current"), "ptyd already runs the new image");
        sent += m.handoffs_sent();
        last = Some(m);
    }
    assert_eq!(sent, 1, "one handoff attempt per pair");
    let mut app = App::connect(last.as_ref().unwrap(), muya_proto::PROTO_MINOR);
    let _ = app.rpc("restore.status", "{}");
    let st = app.rpc("upgrade.status", "{}").unwrap();
    assert_eq!((st["ptyd_deferred"].clone(), st["ptyd_deferred_reason"].clone()), (false.into(), serde_json::Value::Null), "nothing deferred: {st}");
    assert_eq!(st["handoff_failed"], true, "handoff_failed in upgrade.status after two restarts: {st}");
    // A newer handoff that succeeded clears it: the field reports the newest attempt, not any attempt ever made.
    muyad::handoff::Latch::in_dir(&b.state).record("another-pair", "handoff", "ok", new_pid, "").unwrap();
    assert_eq!(app.rpc("upgrade.status", "{}").unwrap()["handoff_failed"], false);
}

/// D19: a `started` record left by a muyad that died mid-attempt is failed by the next start, which sends nothing.
#[test]
fn handoff_started_record_is_failed_by_the_next_muyad() {
    let b = Bundle::new("started");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let pair = m.handoff_pair().expect("pair");
    muyad::handoff::Latch::in_dir(&b.state).record(&pair, "handoff", "started", ptyd.pid(), "").unwrap();
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    assert_eq!(latch(&b)["attempts"][0]["state"], "failed");
    assert_eq!(m2.evaluate(), Some("handoff_failed"));
    assert_eq!(m2.handoffs_sent(), 0);
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.old);
}

/// AC53: denied / too-old writers are never sent `Handoff` (`writer_denied`); must-replace sets the flag and restarts
/// nothing; the compiled (empty) policy hands off.
#[test]
fn handoff_policy_seam_declines_writers_and_never_restarts() {
    let b = Bundle::new("policy");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (_, spid) = app.spawn(&[SH], &b.work());
    let build = status(&m)["ptyd"]["build"].as_str().unwrap().to_owned();
    for (p, reason) in [
        (Policy { denied: vec![build.clone()], ..Default::default() }, "writer_denied"),
        (Policy { min_writer: Some("99.0.0".into()), ..Default::default() }, "writer_denied"),
    ] {
        m.set_handoff_policy(p);
        assert_eq!(m.evaluate(), Some(reason));
        let st = status(&m);
        assert_eq!((st["ptyd_deferred"].clone(), st["ptyd_deferred_reason"].as_str()), (true.into(), Some(reason)));
        assert_eq!(st["ptyd_replace_required"], false);
    }
    m.set_handoff_policy(Policy { must_replace: vec![build.clone()], ..Default::default() });
    m.evaluate();
    assert_eq!(status(&m)["ptyd_replace_required"], true);
    assert_eq!(m.handoffs_sent(), 0, "never sent Handoff");
    assert_eq!(m.ptyd_pid(), Some(ptyd.pid()));
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.old);
    assert!(alive(spid), "must-replace never restarts anything by itself");
    // Control: the compiled policy (empty lists) hands this writer off.
    m.set_handoff_policy(Policy::compiled());
    assert_handoff_ok(&m);
    assert_eq!(status(&m)["ptyd_replace_required"], false);
}

#[test]
fn handoff_policy_verdicts() {
    use muyad::handoff_policy::{WriterVerdict::*, product_version};
    assert_eq!(product_version("0.1.0+5.0.12"), Some(vec![5, 0, 12]));
    assert_eq!(product_version("0.1.0"), Some(vec![0, 1, 0]));
    let p = Policy { denied: vec!["0.1.0+5.0.3".into()], min_writer: Some("5.0.2".into()), must_replace: vec!["0.1.0+5.0.7".into()] };
    assert_eq!(p.verdict("0.1.0+5.0.3"), Denied);
    assert_eq!(p.verdict("0.1.0+5.0.1"), Denied, "below the minimum");
    assert_eq!(p.verdict("0.1.0+5.0.10"), Allowed, "numeric, not lexical");
    assert_eq!(p.verdict("0.1.0+garbage"), Denied, "unparseable under a minimum fails closed");
    assert_eq!(p.verdict("0.1.0+5.0.7"), MustReplace);
    assert_eq!(Policy::compiled().verdict("anything"), Allowed, "first release: empty lists");
}

/// AC64 (daemon half): rolling the bundle back is its own image pair and hands off in the opposite direction.
#[test]
fn handoff_rollback_runs_as_its_own_pair() {
    let b = Bundle::new("rollback");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (deep, dpid) = app.spawn(&[SH, "-c", "i=0; while [ $i -lt 3000 ]; do i=$((i+1)); echo \"line $i\"; done; sleep 600"], &b.work());
    wait_until("output printed", Duration::from_secs(20), || text(&m, deep).contains("line 3000"));
    std::thread::sleep(Duration::from_millis(200));
    let hist = text(&m, deep);
    assert_handoff_ok(&m);
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.new);
    m.set_sibling_ptyd(&b.old);
    assert_handoff_ok(&m);
    assert_eq!(pid_path(ptyd.pid()).unwrap(), b.old);
    assert_eq!(m.ptyd_pid(), Some(ptyd.pid()));
    assert!(alive(dpid));
    assert_eq!(m.sessions()[0].pid, dpid);
    assert_eq!(text(&m, deep), hist, "scrollback kept across both directions");
    let l = latch(&b);
    let ok: Vec<_> = l["attempts"].as_array().unwrap().iter().filter(|r| r["kind"] == "handoff" && r["state"] == "ok").map(|r| r["pair"].clone()).collect();
    assert_eq!(ok.len(), 2, "two pairs: {l}");
    assert_ne!(ok[0], ok[1]);
}

/// D7 legacy: a ptyd speaking 1.3 is never sent `Handoff`; it is `deferred` (`legacy`) while it holds sessions.
#[test]
fn handoff_legacy_ptyd_is_deferred() {
    let b = Bundle::new("legacy");
    let fake = FakePtyd::start(&b.sock, 3, Script::Never);
    let (m, _) = b.muyad_on_fake();
    assert_eq!(m.evaluate(), Some("legacy"));
    let st = status(&m);
    assert_eq!((st["ptyd_deferred"].clone(), st["ptyd_deferred_reason"].as_str()), (true.into(), Some("legacy")));
    assert_eq!(m.handoffs_sent(), 0);
    assert_eq!(fake.handoffs(), 0);
}

/// §2.1 refusal: nothing changed in ptyd, the link stays, input held during the attempt is delivered, the pair is
/// latched `failed` (D19 "any other outcome") and the reason is reported.
#[test]
fn handoff_refusal_keeps_the_link_and_delivers_held_input() {
    let b = Bundle::new("refused");
    let fake = FakePtyd::start(&b.sock, 4, Script::Refuse { delay: Duration::from_millis(400) });
    let (m, _) = b.muyad_on_fake();
    // A 1.3 app: with zero sessions a 1.4 app would make this an idle replacement instead (D7).
    let mut app = App::connect(&m, muya_proto::MINOR_UPGRADE);
    let h = {
        let m = m.clone();
        std::thread::spawn(move || m.evaluate())
    };
    wait_until("handoff under way", Duration::from_secs(5), || m.phase() == muyad::Phase::Handoff);
    app.input(9, b"held-bytes");
    assert_eq!(h.join().unwrap(), Some("handoff_failed"));
    assert!(m.is_linked());
    wait_until("held input delivered", Duration::from_secs(5), || fake.input() == b"held-bytes");
    let st = status(&m);
    assert_eq!(st["ptyd_deferred_reason"], "handoff_failed");
    assert!(st["last_handoff_refused"].as_str().unwrap().contains("VerifyFailed"), "{st}");
    assert_eq!(m.evaluate(), Some("handoff_failed"));
    assert_eq!(fake.handoffs(), 1, "a refused pair is not asked again");
}

/// §2.1 "may be retried" within D19: a `ProbeFailed` before `HandoffStarting` (nothing exec'd; a cold first exec of a
/// fresh install can miss the 2 s probe) is retried after the backoff, at most `TRANSIENT_TRIES` times per pair.
#[test]
fn handoff_probe_refusal_is_retried_a_bounded_number_of_times() {
    use muyad::handoff::TRANSIENT_TRIES;
    let b = Bundle::new("probe");
    let fake = FakePtyd::start(&b.sock, 4, Script::RefuseAs(muya_proto::HandoffRefusal::ProbeFailed));
    let (m, _) = b.muyad_on_fake();
    let _app = App::connect(&m, muya_proto::MINOR_UPGRADE);
    for n in 1..TRANSIENT_TRIES {
        assert_eq!(m.evaluate(), Some("handoff_retrying"));
        assert_eq!(m.evaluate(), Some("handoff_retrying"), "no retry before the backoff");
        assert_eq!(fake.handoffs(), n as usize);
        assert_eq!(status(&m)["ptyd_deferred_reason"], "handoff_retrying");
        age_latch(&b);
    }
    // A new muyad keeps the count (it is in the latch, not in memory).
    let (m2, _) = b.muyad_on_fake();
    let _app2 = App::connect(&m2, muya_proto::MINOR_UPGRADE);
    assert_eq!(m2.evaluate(), Some("handoff_failed"));
    age_latch(&b);
    assert_eq!(m2.evaluate(), Some("handoff_failed"));
    assert_eq!(fake.handoffs(), TRANSIENT_TRIES as usize, "bounded per pair");
    assert_eq!(latch(&b)["attempts"][0]["state"], "failed");
}

/// AC55 / D25: the re-link after `HandoffStarting` is verified like any link; a refused verdict fails the handoff and
/// muyad gives up its link (exit 2 in the binary) instead of serving an unverified image.
#[test]
fn handoff_relink_to_an_unverified_ptyd_fails() {
    let b = Bundle::new("unverified");
    let ptyd = Ptyd::start(&b.old, &b.sock, &[]);
    let reject = Arc::new(AtomicBool::new(false));
    let verifier: muyad::PtydVerifier = {
        let reject = reject.clone();
        Box::new(move |s| if reject.load(Ordering::SeqCst) { Err("test: refused".into()) } else { muyad::handoff_policy::verify_ptyd_peer(s) })
    };
    let (m, lost) = b.muyad_with("0.1.0+5.0.99", Some(verifier));
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    app.spawn(&[SH], &b.work());
    // Control: the same stack with an accepting verifier hands off (see handoff_keeps_sessions_same_pid_new_image).
    reject.store(true, Ordering::SeqCst);
    assert_eq!(m.evaluate(), Some("handoff_failed"));
    assert!(m.ptyd_unverified());
    assert_eq!(*lost.lock().unwrap(), vec![2]);
    assert_eq!(latch(&b)["attempts"][0]["state"], "failed");
    assert!(status(&m)["last_handoff_refused"].as_str().unwrap().contains("re-link refused"));
    assert!(alive(ptyd.pid()), "ptyd and its sessions are never acted against on a failed check");
}

/// §2.1: `HandoffStarting` then `HandoffRefused { ExecFailed }` on the same link (the two-message failure).
#[test]
fn handoff_exec_failure_after_starting_keeps_the_link() {
    let b = Bundle::new("execfail");
    let fake = FakePtyd::start(&b.sock, 4, Script::ExecFails);
    let (m, _) = b.muyad_on_fake();
    assert_eq!(m.evaluate(), Some("handoff_failed"));
    assert!(m.is_linked());
    assert!(status(&m)["last_handoff_refused"].as_str().unwrap().contains("ExecFailed"));
    // The link still answers in order after the unsolicited second message.
    assert!(matches!(m.request(Control::List), Ok(Control::Sessions { .. })));
    assert_eq!(fake.handoffs(), 1);
}

/// §2.1 timeout: `HandoffStarting`, then the link closes and nothing comes back within 15 s: failed, and only then
/// does muyad give up its link (exit 2 in the binary).
#[test]
fn handoff_without_relink_in_15s_fails_and_exits() {
    let b = Bundle::new("norelink");
    let fake = FakePtyd::start(&b.sock, 4, Script::StartThenVanish);
    let (m, lost) = b.muyad_on_fake();
    let t = std::time::Instant::now();
    assert_eq!(m.evaluate(), Some("handoff_failed"));
    assert!(t.elapsed() >= muyad::handoff::RELINK_WINDOW - Duration::from_millis(500), "waited the window: {:?}", t.elapsed());
    assert_eq!(*lost.lock().unwrap(), vec![2]);
    assert_eq!(latch(&b)["attempts"][0]["state"], "failed");
    drop(fake);
}

/// Outside a handoff, losing ptyd still ends muyad (launchd restarts it) — unchanged behaviour.
#[test]
fn handoff_link_loss_outside_a_handoff_still_exits() {
    let b = Bundle::new("lossnormal");
    let fake = FakePtyd::start(&b.sock, 4, Script::Never);
    let (_m, lost) = b.muyad_on_fake();
    fake.close_all();
    wait_until("link loss reported", Duration::from_secs(5), || !lost.lock().unwrap().is_empty());
    assert_eq!(*lost.lock().unwrap(), vec![2]);
}
