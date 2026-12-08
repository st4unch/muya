//! Security review M1: an e2e build's env overrides never name a production launchd job or app id.
//! Run with `cargo test -p muya-switchover --features e2e --test e2e_namespace`.
#![cfg(feature = "e2e")]

use muya_switchover::{launchd, v5};

// One test: the overrides are process env, so the cases run in sequence.
#[test]
fn e2e_overrides_outside_the_e2e_namespace_are_dropped() {
    std::env::set_var(
        "MUYA_SWITCHOVER_E2E_LABELS",
        "com.staunch.muya.muyad, com.staunch.muya.e2e.ptyd,com.staunch.muya.e2evil.muyad,com.staunch.muya.ptyd,com.staunch.muya.e2e.",
    );
    let labels = launchd::service_labels();
    assert_eq!(labels, ["com.staunch.muya.e2e.ptyd"], "only the e2e label survives");
    // What Post::HandOver runs (switchover_host.rs): no production job may be booted out.
    let script = launchd::handover_script(501, &labels, 2).unwrap();
    assert!(!script.contains("gui/501/com.staunch.muya.muyad") && !script.contains("gui/501/com.staunch.muya.ptyd"), "{script}");
    assert!(!script.contains("e2evil"), "{script}");

    std::env::set_var("MUYA_SWITCHOVER_E2E_LABELS", "com.staunch.muya.muyad,com.staunch.muya.ptyd");
    assert_eq!(
        launchd::service_labels(),
        ["com.staunch.muya.e2e.muyad", "com.staunch.muya.e2e.ptyd"],
        "nothing left: the compiled e2e labels, never the production ones"
    );

    std::env::set_var("MUYA_SWITCHOVER_E2E_RELEASE_ID", "com.staunch.muya");
    std::env::set_var("MUYA_SWITCHOVER_E2E_LEGACY_ID", "com.staunch.muya.e2e.native");
    let ids = v5::ids();
    assert_eq!((ids.release.as_str(), ids.legacy.as_str()), ("com.staunch.muya.e2e", "com.staunch.muya.e2e.native"), "a production release id falls back to the e2e pair");
    assert_eq!(v5::kind_of("com.staunch.muya", &ids), v5::Kind::Other, "the production app is not this build's release app");

    std::env::set_var("MUYA_SWITCHOVER_E2E_RELEASE_ID", "com.staunch.muya.e2e.r");
    std::env::set_var("MUYA_SWITCHOVER_E2E_LEGACY_ID", "com.staunch.muya.native");
    assert_eq!(v5::ids().legacy, "com.staunch.muya.e2e.native", "a production legacy id falls back too");

    std::env::set_var("MUYA_SWITCHOVER_E2E_RELEASE_ID", "com.staunch.muya.e2e.r");
    std::env::set_var("MUYA_SWITCHOVER_E2E_LEGACY_ID", "com.staunch.muya.e2e.r.native");
    let ids = v5::ids();
    assert_eq!((ids.release.as_str(), ids.legacy.as_str()), ("com.staunch.muya.e2e.r", "com.staunch.muya.e2e.r.native"), "in-namespace overrides still work");

    // muyad's accepted list feeds `identifier "{id}"` of a code requirement: requirement syntax must never get through.
    std::env::set_var("MUYA_SWITCHOVER_E2E_RELEASE_ID", r#"com.staunch.muya.e2e.x" or identifier "com.staunch.muya"#);
    std::env::set_var("MUYA_SWITCHOVER_E2E_LEGACY_ID", "com.staunch.muya.e2e.x.native");
    let ids = v5::ids();
    assert_eq!((ids.release.as_str(), ids.legacy.as_str()), ("com.staunch.muya.e2e", "com.staunch.muya.e2e.native"), "quoted id falls back");

    for k in ["MUYA_SWITCHOVER_E2E_LABELS", "MUYA_SWITCHOVER_E2E_RELEASE_ID", "MUYA_SWITCHOVER_E2E_LEGACY_ID"] {
        std::env::remove_var(k);
    }
}

#[test]
fn the_namespace_test_is_dotted_not_a_prefix() {
    use muya_switchover::in_e2e_namespace as ns;
    assert!(ns("com.staunch.muya.e2e") && ns("com.staunch.muya.e2e.muyad"));
    for bad in ["", "com.staunch.muya", "com.staunch.muya.muyad", "com.staunch.muya.e2evil", "com.staunch.muya.e2e.", "xcom.staunch.muya.e2e"] {
        assert!(!ns(bad), "{bad}");
    }
    // An id is interpolated into `identifier "…"` of a code requirement (muya-peer verify): no quote, space or slash.
    for bad in [r#"com.staunch.muya.e2e.a" or identifier "com.staunch.muya"#, "com.staunch.muya.e2e.a b", "com.staunch.muya.e2e.a/b", "com.staunch.muya.e2e.a\n"] {
        assert!(!ns(bad), "{bad:?}");
    }
}
