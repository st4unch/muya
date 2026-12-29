//! A guide of a companion build is served beside Muya's own while it is available. One test: a guide is registered once per process.

use muya_core::inventory::{discovery, model::Snapshot, own};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(true);
const TEXT: &str = "---\nname: extra\ndescription: Explains the extra part.\n---\n\n# Extra\n";

#[test]
fn an_added_guide_is_served_while_it_is_available() {
    own::add_guide(("extra", || ON.load(Ordering::SeqCst).then_some(TEXT)));
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().canonicalize().unwrap();
    let read = |guest| {
        let s = own::added(&Snapshot::default(), &dir, guest).unwrap();
        discovery::read(&s, json!({"id": "muya:skill:extra"})).map(|r| r["resource"]["document"].as_str().unwrap().contains("# Extra")).unwrap_or(false)
    };
    assert!(read(false) && read(true));
    ON.store(false, Ordering::SeqCst);
    assert!(!read(false));
}
