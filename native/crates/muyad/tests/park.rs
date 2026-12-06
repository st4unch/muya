//! PRD update-keeps-sessions P1.7 / D14 (daemon half of AC42): before a planned exit `upgrade.begin` parks each
//! terminal's full VT snapshot in ptyd; the next muyad takes it back and applies only the ring after its sequence.

mod common;

use common::*;
use muya_proto::{Control, ErrorCode};
use std::time::Duration;

/// Byte-heavy rows (an SGR per cell): 1 MiB of ring holds far fewer rows than muyad's scrollback, so only a park
/// brings the deep history back.
const DEEP: &str = r#"perl -e 'for $i (1..4000) { print "L$i "; for $j (1..60) { printf "\e[38;5;%dmx", $j } print "\e[0m\n" } print "DONE\n"'; sleep 600"#;

fn start(tag: &str, park: bool) -> (Bundle, Ptyd, std::sync::Arc<muyad::Muyad>, App, u64, String) {
    let b = Bundle::new(tag);
    // The sibling itself: no handoff in these tests.
    let p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    m.set_test_hooks(muyad::TestHooks { disable_park: !park, ..Default::default() });
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, _) = app.spawn(&["/bin/sh", "-c", DEEP], &b.work());
    wait_until("deep output printed", Duration::from_secs(60), || text(&m, id).contains("DONE"));
    std::thread::sleep(Duration::from_millis(300));
    let t = text(&m, id);
    (b, p, m, app, id, t)
}

#[test]
fn park_keeps_full_scrollback_across_a_planned_muyad_restart() {
    let (b, _p, m1, mut app, id, before) = start("park", true);
    let r = app.rpc("upgrade.begin", "{}").unwrap();
    assert_eq!((r["mode"].as_str(), r["parked"].as_u64(), r["sessions"].as_u64()), (Some("live"), Some(1), Some(1)), "{r}");
    assert_eq!(app.rpc("upgrade.begin", "{}").unwrap(), r, "a second caller gets the first call's result (D27)");
    drop(m1);
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    let after = text(&m2, id);
    assert!(before.lines().count() > 2000, "deep enough: {} lines", before.lines().count());
    assert_eq!(after.lines().count(), before.lines().count(), "full scrollback kept");
    assert_eq!(after, before, "same history text");
    // A parked snapshot is taken back once: a third muyad finds nothing parked and rebuilds from the ring.
    let (m3, _) = b.muyad("0.1.0+5.0.99");
    wait_until("the ring tail is replayed", Duration::from_secs(20), || text(&m3, id).contains("DONE"));
    assert!(text(&m3, id).lines().count() < before.lines().count());
}

/// AC42 negative control: without park the same restart loses the deep history (ring only).
#[test]
fn park_control_without_park_loses_deep_scrollback() {
    let (b, _p, _m1, mut app, id, before) = start("nopark", false);
    let r = app.rpc("upgrade.begin", "{}").unwrap();
    assert_eq!(r["parked"], 0);
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    wait_until("the ring tail is replayed", Duration::from_secs(20), || text(&m2, id).contains("DONE"));
    let after = text(&m2, id);
    assert!(after.lines().count() < before.lines().count(), "control: no park loses deep scrollback ({} vs {})", after.lines().count(), before.lines().count());
}

/// D14: when the ring no longer reaches back to the parked sequence the snapshot is dropped and the ring alone used.
#[test]
fn park_with_a_gap_falls_back_to_the_ring() {
    let b = Bundle::new("parkgap");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m1, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    let script = r#"echo FIRST; read x; perl -e 'for $i (1..3000) { print "M$i "; for $j (1..60) { printf "\e[38;5;%dmx", $j } print "\e[0m\n" } print "LAST\n"'; sleep 600"#;
    let (id, _) = app.spawn(&["/bin/sh", "-c", script], &b.work());
    wait_until("first line", Duration::from_secs(10), || text(&m1, id).contains("FIRST"));
    assert_eq!(app.rpc("upgrade.begin", "{}").unwrap()["parked"], 1);
    drop(m1);
    // More than the ring after the park, while no muyad runs: raw input through a link that unparks nothing.
    let mut raw = std::os::unix::net::UnixStream::connect(&b.sock).unwrap();
    use std::io::Write;
    raw.write_all(&muya_proto::Frame::Control(muya_proto::hello(muya_proto::Role::Muyad, "x")).encode()).unwrap();
    raw.write_all(&muya_proto::Frame::Input { session: id, data: b"\n".to_vec() }.encode()).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    wait_until("ring tail", Duration::from_secs(60), || text(&m2, id).contains("LAST"));
    let after = text(&m2, id);
    assert!(!after.contains("FIRST"), "a snapshot that the ring does not continue is not used");
    drop(raw);
}

/// ptyd side of park (P1.7): muyad only, bounded, keyed by a live uuid, taken once, gone with the session.
#[test]
fn park_store_is_bounded_and_dies_with_the_session() {
    let b = Bundle::new("parkstore");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let (id, _) = app.spawn(&["/bin/sh"], &b.work());
    let uuid = m.sessions()[0].uuid.clone().unwrap();
    let big = muya_proto::b64_encode(&vec![7u8; muya_proto::PARK_MAX_BYTES + 1]);
    assert!(matches!(m.request(Control::Park { uuid: uuid.clone(), seq: 1, snapshot: big }), Ok(Control::Error { code: ErrorCode::TooLarge, .. })));
    assert_eq!(m.request(Control::Unpark { uuid: uuid.clone() }).unwrap(), Control::NotParked);
    let other = muya_proto::uuid_v4_from([9; 16]);
    assert!(matches!(m.request(Control::Park { uuid: other.clone(), seq: 1, snapshot: "AA==".into() }), Ok(Control::Error { code: ErrorCode::NoSuchSession, .. })));
    assert_eq!(m.request(Control::Park { uuid: uuid.clone(), seq: 3, snapshot: muya_proto::b64_encode(b"one") }).unwrap(), Control::Ok);
    assert_eq!(m.request(Control::Park { uuid: uuid.clone(), seq: 4, snapshot: muya_proto::b64_encode(b"two") }).unwrap(), Control::Ok);
    assert_eq!(m.request(Control::Unpark { uuid: uuid.clone() }).unwrap(), Control::Parked { seq: 4, snapshot: muya_proto::b64_encode(b"two") }, "a second park replaces the first");
    assert_eq!(m.request(Control::Unpark { uuid: uuid.clone() }).unwrap(), Control::NotParked, "taken once");
    assert_eq!(m.request(Control::Park { uuid: uuid.clone(), seq: 5, snapshot: muya_proto::b64_encode(b"x") }).unwrap(), Control::Ok);
    app.send(Control::Close { id });
    app.control(Duration::from_secs(5), |c| matches!(c, Control::Ok).then_some(())).unwrap();
    assert!(matches!(m.request(Control::Unpark { uuid }), Ok(Control::Error { code: ErrorCode::NoSuchSession, .. })), "gone with the session");
}

/// A terminal on the alternate screen is not parked (the VT snapshot holds only the active screen); the ring brings
/// both screens back, so the primary scrollback returns when the program leaves the alternate screen.
#[test]
fn park_keeps_the_primary_screen_under_an_alternate_screen() {
    let b = Bundle::new("parkalt");
    let _p = Ptyd::start(&b.new, &b.sock, &[]);
    let (m1, _) = b.muyad("0.1.0+5.0.99");
    let mut app = App::connect(&m1, muya_proto::PROTO_MINOR);
    let script = r#"i=0; while [ $i -lt 200 ]; do i=$((i+1)); echo "P$i"; done; printf '\033[?1049h\033[HALT-SCREEN'; read x; printf '\033[?1049l'; echo BACK; sleep 600"#;
    let (id, _) = app.spawn(&["/bin/sh", "-c", script], &b.work());
    wait_until("alt screen drawn", Duration::from_secs(10), || text(&m1, id).contains("ALT-SCREEN"));
    let before = text(&m1, id);
    assert_eq!(app.rpc("upgrade.begin", "{}").unwrap()["parked"], 0);
    drop(m1);
    let (m2, _) = b.muyad("0.1.0+5.0.99");
    wait_until("alternate screen as it was", Duration::from_secs(10), || text(&m2, id) == before);
    let mut app2 = App::connect(&m2, muya_proto::PROTO_MINOR);
    app2.input(id, b"\n");
    wait_until("left the alternate screen", Duration::from_secs(10), || text(&m2, id).contains("BACK"));
    let after = text(&m2, id);
    assert!(after.contains("P1\n") && after.contains("P200"), "primary scrollback back: {after}");
    assert!(!after.contains("ALT-SCREEN"));
}
