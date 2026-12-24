use muya_core::{
    inventory::{
        discovery,
        load::{Caller, Loads},
        model::{Item, Snapshot},
    },
    workspace_roots,
};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink, path::PathBuf, sync::Once};
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    dir: PathBuf,
    snapshot: Snapshot,
    store: Loads,
    owner: Caller,
    reference: Value,
}

impl Fixture {
    fn new() -> Self {
        static SET: Once = Once::new();
        SET.call_once(|| {
            workspace_roots::set_workspace_roots(vec![std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .display()
                .to_string()])
            .unwrap()
        });
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap().join("skill");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "Use x.md").unwrap();
        fs::write(dir.join("x.md"), "template-marker-91c").unwrap();
        fs::write(dir.parent().unwrap().join("x.md"), "outside").unwrap();
        let item = Item {
            id: "s".into(),
            kind: "skill".into(),
            file: dir.join("SKILL.md").display().to_string(),
            origin: "user".into(),
            state: "active".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            items: vec![item],
            ..Default::default()
        };
        let owner = Caller::bind("one".into(), std::process::id() as i32, &dir, false).unwrap();
        let store = Loads::default();
        let bundle = store
            .load(owner.clone(), &snapshot, json!({"skill_ids":["s"]}))
            .unwrap();
        assert_eq!(bundle["trust"], "installed-resource");
        assert_eq!(bundle["resources"][0]["source"]["id"], "s");
        let reference = json!({"load_id":bundle["load_id"],"relative_path":"x.md"});
        Self {
            _tmp: tmp,
            dir,
            snapshot,
            store,
            owner,
            reference,
        }
    }
    fn reject(&self, path: &str) {
        let mut req = self.reference.clone();
        req["relative_path"] = json!(path);
        let e = self.store.read(self.owner.clone(), req).unwrap_err();
        assert_eq!(e["code"], "INVALID_REFERENCE");
        assert_eq!(e.as_object().unwrap().len(), 2);
        assert!(e["message"].is_string());
    }
}
#[test]
fn absolute_path() {
    let f = Fixture::new();
    f.reject(f.dir.join("x.md").to_str().unwrap());
}
#[test]
fn parent_path() {
    Fixture::new().reject("../x.md");
}
#[test]
fn outside_symlink() {
    let f = Fixture::new();
    symlink("../x.md", f.dir.join("link.md")).unwrap();
    f.reject("link.md");
}
#[test]
fn outside_hardlink() {
    let f = Fixture::new();
    fs::hard_link(f.dir.parent().unwrap().join("x.md"), f.dir.join("link.md")).unwrap();
    f.reject("link.md");
}
#[test]
fn dotenv() {
    let f = Fixture::new();
    for p in [
        ".env",
        ".env.txt",
        "Credentials.md",
        "private.key.txt",
        "run.sh",
    ] {
        fs::write(f.dir.join(p), "outside").unwrap();
        f.reject(p);
    }
}
#[test]
fn oversized() {
    let f = Fixture::new();
    fs::write(f.dir.join("x.md"), vec![0; 65 * 1024]).unwrap();
    f.reject("x.md");
    assert!(f.store.read(f.owner, f.reference).unwrap_err()["message"]
        .as_str()
        .unwrap()
        .contains("66560"));
}
#[test]
fn owner_hash_and_restart() {
    let f = Fixture::new();
    let other = Caller::bind("two".into(), std::process::id() as i32, &f.dir, false).unwrap();
    assert_eq!(
        f.store.read(other, f.reference.clone()).unwrap_err()["code"],
        "FORBIDDEN"
    );
    assert_eq!(
        Loads::default()
            .read(f.owner.clone(), f.reference.clone())
            .unwrap_err()["code"],
        "RESOURCE_NOT_FOUND"
    );
    let r = f.store.read(f.owner.clone(), f.reference.clone()).unwrap();
    assert_eq!(r["document"], "template-marker-91c");
    assert_eq!(r["trust"], "installed-resource");
    fs::write(f.dir.join("SKILL.md"), "edited").unwrap();
    assert_eq!(
        f.store
            .read(f.owner.clone(), f.reference.clone())
            .unwrap_err()["code"],
        "RESOURCE_CHANGED"
    );
    fs::write(f.dir.join("SKILL.md"), "Use x.md").unwrap();
    assert_eq!(
        f.store.read(f.owner, f.reference).unwrap_err()["code"],
        "RESOURCE_NOT_FOUND"
    );
}
#[test]
fn references_are_pinned_too() {
    let f = Fixture::new();
    f.store.read(f.owner.clone(), f.reference.clone()).unwrap();
    fs::write(f.dir.join("x.md"), "edited").unwrap();
    assert_eq!(
        f.store.read(f.owner, f.reference).unwrap_err()["code"],
        "RESOURCE_CHANGED"
    );
}
#[test]
fn eviction_disabled_and_total_size() {
    let mut f = Fixture::new();
    for _ in 0..16 {
        f.store
            .load(f.owner.clone(), &f.snapshot, json!({"skill_ids":["s"]}))
            .unwrap();
    }
    assert_eq!(
        f.store.read(f.owner.clone(), f.reference).unwrap_err()["code"],
        "RESOURCE_NOT_FOUND"
    );
    f.snapshot.items[0].state = "disabled".into();
    assert_eq!(
        f.store
            .load(f.owner.clone(), &f.snapshot, json!({"skill_ids":["s"]}))
            .unwrap_err()["code"],
        "INCOMPATIBLE_RESOURCE"
    );
    f.snapshot.items[0].state = "active".into();
    fs::write(f.dir.join("SKILL.md"), vec![b'x'; 65536]).unwrap();
    assert_eq!(
        f.store
            .load(f.owner, &f.snapshot, json!({"skill_ids":["s","s","s"]}))
            .unwrap_err()["code"],
        "INVALID_REFERENCE"
    );
}
#[test]
fn hook_and_plugin_only_return_metadata() {
    let mut f = Fixture::new();
    let sentinel = f.dir.join("ran");
    for kind in ["hook", "plugin"] {
        let cmd = format!("touch {}", sentinel.display());
        let item = Item {
            id: kind.into(),
            kind: kind.into(),
            name: "fixture".into(),
            command: cmd.clone(),
            script: cmd,
            handler_type: "command".into(),
            ..Default::default()
        };
        f.snapshot.items.push(item);
        let out = discovery::read(&f.snapshot, json!({"id":kind})).unwrap();
        assert_eq!(out["resource"]["kind"], kind);
        assert!(out["resource"].get("document").is_none());
        assert!(!out.to_string().contains("touch "));
        assert!(!sentinel.exists());
    }
}

#[test]
fn canonical_folder_is_required_and_cannot_be_swapped() {
    let f = Fixture::new();
    let pid = std::process::id() as i32;
    let alias = f.dir.join("alias");
    symlink("/", &alias).unwrap();
    for path in [alias, f.dir.join("missing")] {
        assert_eq!(
            Caller::bind("one".into(), pid, &path, false).err().unwrap()["code"],
            "FORBIDDEN"
        );
    }
    let other = Caller::bind("one".into(), pid, f.dir.parent().unwrap(), false).unwrap();
    assert_eq!(
        f.store.read(other, f.reference).unwrap_err()["code"],
        "FORBIDDEN"
    );
}

#[test]
fn two_loaded_skills_require_an_explicit_member_id() {
    let mut f = Fixture::new();
    let mut other = f.snapshot.items[0].clone();
    other.id = "two".into();
    let folder = f.dir.parent().unwrap().join("other");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("SKILL.md"), "other instructions").unwrap();
    fs::write(folder.join("x.md"), "other reference").unwrap();
    other.file = folder.join("SKILL.md").display().to_string();
    f.snapshot.items.push(other);
    let bundle = f
        .store
        .load(
            f.owner.clone(),
            &f.snapshot,
            json!({"skill_ids":["s","two"]}),
        )
        .unwrap();
    let mut req = json!({"load_id":bundle["load_id"],"relative_path":"x.md"});
    for id in [Value::Null, json!("unknown")] {
        req["id"] = id;
        assert_eq!(
            f.store.read(f.owner.clone(), req.clone()).unwrap_err()["code"],
            "INVALID_REFERENCE"
        );
    }
    req["id"] = json!("two");
    assert_eq!(
        f.store.read(f.owner, req).unwrap()["document"],
        "other reference"
    );
}
