//! Several writers at once: threads of one muyad, and a second copy of Muya that has the same vault open.

use super::*;
use std::sync::mpsc::{channel, Receiver};

const LIMIT: Duration = Duration::from_secs(30);

/// On a thread that nobody joins, so that a writer which hangs fails its test instead of the whole run.
fn start<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tell, told) = channel();
    std::thread::spawn(move || tell.send(f()));
    told
}

#[track_caller]
fn ends<T>(told: &Receiver<T>) -> T {
    told.recv_timeout(LIMIT).expect("a writer hangs or has panicked")
}

fn adds(store: Arc<CredStore>, path: PathBuf, label: String) -> Result<(), String> {
    add_credential_at(&store, &path, label, String::new(), "token".into(), "value".into()).map(|_| ())
}

fn input(id: &str, label: &str) -> CredInput {
    CredInput { id: Some(id.into()), label: label.into(), username: "n".into(), secret_kind: "token".into(), secret: Zeroizing::new("n".into()), description: String::new(), group: "n".into(), key_passphrase: None }
}

/// A writer that is refused must not take the lock's list away from the writer that has it, nor wait for itself.
#[test]
fn writers_that_overlap_are_told_busy_and_nobody_hangs() {
    let f = fx();
    f.on("pause-P2");
    // A paused save also has its own store, so the two others come with stores of their own and meet it at the process lock.
    let paused = start({ let (s, p) = (f.store.clone(), f.path.clone()); move || adds(s, p, "paused".into()) });
    f.reached("P2");
    let began = Instant::now();
    let save = start({ let (s, p) = (Arc::new(f.other(OLD)), f.path.clone()); move || adds(s, p, "refused".into()) });
    let change = start({ let p = f.path.clone(); move || change::change_at(&p, &CredStore::default(), OLD, NEW) });
    assert_eq!(fails(ends(&save)), process_lock::BUSY);
    assert_eq!(fails(ends(&change)), process_lock::BUSY);
    assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    // Their end left the lock with its holder.
    let third = start({ let (s, p) = (Arc::new(f.other(OLD)), f.path.clone()); move || adds(s, p, "refused".into()) });
    assert_eq!(fails(ends(&third)), process_lock::BUSY);
    f.off("pause-P2");
    ends(&paused).unwrap();
    f.add("later").unwrap();
    assert_eq!(f.labels(OLD), ["one", "two", "paused", "later"]);
}

#[test]
fn many_savers_and_a_change_at_once_lose_nothing() {
    let f = fx();
    let savers: Vec<_> = (0..8)
        .map(|n| {
            let (store, path) = (f.store.clone(), f.path.clone());
            start(move || {
                let names = (0..4).map(|i| format!("saver-{n}-{i}"));
                names.filter(|name| match adds(store.clone(), path.clone(), name.clone()) {
                    Ok(()) => true,
                    Err(e) => { assert_eq!(e, process_lock::BUSY); false }
                }).collect::<Vec<_>>()
            })
        })
        .collect();
    let (store, path) = (f.store.clone(), f.path.clone());
    let change = start(move || loop {
        match change::change_at(&path, &store, OLD, NEW) {
            Err(e) if e == process_lock::BUSY => {}
            done => return done.map(|_| ()),
        }
    });
    let mut saved: Vec<String> = savers.iter().flat_map(ends).collect();
    ends(&change).unwrap();
    assert!(!saved.is_empty() && !f.opens(OLD));
    saved.extend(["one".into(), "two".into()]);
    saved.sort();
    let mut kept = f.labels(NEW);
    kept.sort();
    assert_eq!(kept, saved);
}

/// `edit` on the open store after a second holder has added "theirs", changed "two" and removed "one".
fn after_a_second_holder(edit: impl Fn(&Fx) -> Result<(), String>) -> (Fx, Result<(), String>) {
    let f = fx();
    let other = f.other(OLD);
    credstore_cred_upsert(input("2", "their two"), &other).unwrap();
    credstore_cred_remove("1".into(), &other).unwrap();
    add_credential_at(&other, &f.path, "theirs".into(), String::new(), "token".into(), "v".into()).unwrap();
    gateway_oauth_set(&other, "x", Some(Zeroizing::new("their token".into()))).unwrap();
    // A save that fails leaves the open store as it was in the file, not as it was before.
    f.on("fail-rename");
    let bytes = f.bytes();
    let refused = edit(&f);
    f.off("fail-rename");
    assert!(refused.is_err() && f.bytes() == bytes);
    assert!(f.data() == unlock_at(&f.path, OLD.as_bytes()).unwrap().data);
    let done = edit(&f);
    let file = unlock_at(&f.path, OLD.as_bytes()).unwrap().data;
    assert!(f.data() == file, "memory and file are the same again");
    assert_eq!(file.gateway_oauth["y"].as_str(), "ty");
    (f, done)
}

#[test]
fn an_add_keeps_what_a_second_holder_saved() {
    let (f, done) = after_a_second_holder(|f| f.add("mine"));
    done.unwrap();
    assert_eq!(f.labels(OLD), ["their two", "theirs", "mine"]);
    // And the other way round, as often as they like.
    let other = f.other(OLD);
    for i in 0..3 {
        f.add(&format!("mine {i}")).unwrap();
        add_credential_at(&other, &f.path, format!("theirs {i}"), String::new(), "token".into(), "v".into()).unwrap();
    }
    assert_eq!(f.labels(OLD).len(), 9);
    // The name is taken in the file, so the rule against a second entry of that name holds too.
    assert_eq!(fails(f.add("theirs 2")), "a secret named 'theirs 2' already exists");
    // Memory has their last entry now, so a change goes through.
    f.change().unwrap();
    assert_eq!(f.labels(NEW).len(), 9);
}

#[test]
fn an_edit_keeps_what_a_second_holder_saved() {
    let (f, done) = after_a_second_holder(|f| credstore_cred_upsert(input("2", "my two"), &f.store).map(|_| ()));
    done.unwrap();
    assert_eq!(f.labels(OLD), ["my two", "theirs"]);
    // By name, as an agent does it: the fields it does not name are the ones of the file.
    let (f, done) = after_a_second_holder(|f| edit_credential_at(&f.store, &f.path, "2", CredEdit { description: Some("new".into()), ..Default::default() }).map(|_| ()));
    done.unwrap();
    let two = &unlock_at(&f.path, OLD.as_bytes()).unwrap().data.credentials[0];
    assert_eq!((two.label.as_str(), two.secret.as_str(), two.description.as_str()), ("their two", "n", "new"));
    let (f, done) = after_a_second_holder(|f| credstore_cred_upsert(input("1", "gone"), &f.store).map(|_| ()));
    assert_eq!(fails(done), "credential not found");
    assert_eq!(f.labels(OLD), ["their two", "theirs"]);
}

#[test]
fn a_removal_keeps_what_a_second_holder_saved() {
    let (f, done) = after_a_second_holder(|f| credstore_cred_remove("2".into(), &f.store));
    done.unwrap();
    assert_eq!(f.labels(OLD), ["theirs"]);
    let (f, done) = after_a_second_holder(|f| credstore_cred_remove("1".into(), &f.store));
    assert_eq!(fails(done), "credential not found");
    assert_eq!(f.labels(OLD), ["their two", "theirs"]);
}

#[test]
fn provider_and_sign_in_saves_keep_what_a_second_holder_saved() {
    let (f, done) = after_a_second_holder(|f| model_secret_set(&f.store, "mine", Some(ModelSecret::default())).map(|_| ()));
    done.unwrap();
    assert_eq!(f.labels(OLD), ["their two", "theirs"]);
    assert_eq!(f.data().model_providers.len(), 2);
    let (f, done) = after_a_second_holder(|f| gateway_oauth_set(&f.store, "z", Some(Zeroizing::new("my token".into()))));
    done.unwrap();
    assert_eq!(f.labels(OLD), ["their two", "theirs"]);
    assert_eq!(["x", "z"].map(|n| f.data().gateway_oauth[n].to_string()), ["their token", "my token"]);
}

/// A Muya before 5.0.28 writes what it had in memory, whatever the file has got since.
#[test]
fn what_an_older_muya_lost_from_the_file_is_put_back() {
    let edits: [(&str, fn(&Fx) -> Result<(), String>); 2] = [("a save", |f| f.add("mine")), ("nothing to write", |f| { refresh(&f.store); Ok(()) })];
    for (what, edit) in edits {
        let f = fx();
        let mut old = unlock_at(&f.path, OLD.as_bytes()).unwrap();
        f.add("since then").unwrap();
        model_secret_set(&f.store, "q", Some(ModelSecret::default())).unwrap();
        gateway_oauth_set(&f.store, "w", Some(Zeroizing::new("tw".into()))).unwrap();
        old.data.credentials[1].label = "their two".into();
        (old.data.takes_over, old.data.other, old.data.model_providers) = (false, Default::default(), Default::default());
        seal_to_path(&f.path, &old.key, &old.kdf, &old.data).unwrap();
        edit(&f).unwrap();
        let file = unlock_at(&f.path, OLD.as_bytes()).unwrap().data;
        assert!(file == f.data() && file.takes_over, "{what}");
        assert_eq!(f.labels(OLD)[..3], ["one", "their two", "since then"], "{what}");
        assert_eq!((file.model_providers.len(), file.gateway_oauth["w"].as_str(), file.other.contains_key("newer_map")), (2, "tw", true), "{what}");
        // A removal by a Muya that takes over first stays a removal.
        credstore_cred_remove("1".into(), &f.other(OLD)).unwrap();
        f.add("last").unwrap();
        assert!(!f.labels(OLD).contains(&"one".to_string()), "{what}");
    }
}

#[test]
fn a_file_that_our_key_does_not_open_is_not_replaced() {
    let f = fx();
    let memory = f.data();
    let mut envelope: serde_json::Value = serde_json::from_slice(&f.bytes()).unwrap();
    envelope["nonce"][0] = (envelope["nonce"][0].as_u64().unwrap() ^ 1).into();
    std::fs::write(&f.path, envelope.to_string()).unwrap();
    let before = f.bytes();
    assert!(fails(f.add("mine")).starts_with("The Password Store file cannot be read or is not a Muya vault."));
    assert!(f.bytes() == before && f.data() == memory);
}

#[test]
fn a_number_a_newer_muya_wrote_does_not_block_a_save() {
    let f = fx();
    let number = "1.0715660391465826e-75";
    let mut newer = unlock_at(&f.path, OLD.as_bytes()).unwrap();
    newer.data.other.insert("newer".into(), serde_json::from_str(number).unwrap());
    seal_to_path(&f.path, &newer.key, &newer.kdf, &newer.data).unwrap();
    f.add("after").unwrap();
    f.change().unwrap();
    assert_eq!(serde_json::to_string(&unlock_at(&f.path, NEW.as_bytes()).unwrap().data.other["newer"]).unwrap(), number);
}

/// The file has the new password before the Keychain has the new key.
#[test]
fn a_touch_id_unlock_during_a_change_does_not_turn_touch_id_off() {
    for point in ["P3", "before-keychain"] {
        let f = fx();
        f.keychain(Some(&f.key()));
        set_biometric_pref(true).unwrap();
        f.lock();
        let running = f.change_until(point);
        assert!(fails(block(credstore_unlock_biometric(&f.store))).contains("Try again"), "{point}");
        assert!(f.touch_id() && f.switch("keychain/item").exists(), "{point}");
        f.off(&format!("pause-{point}"));
        assert!(matches!(running.join().unwrap().unwrap().touch_id, Some(Ok(()))), "{point}");
        block(credstore_unlock_biometric(&f.store)).unwrap();
        assert!(f.touch_id() && is_unlocked(&f.store));
    }
}

/// The key is read, then the whole change passes, then the key turns out to be the old one.
#[test]
fn a_change_that_ended_during_a_touch_id_unlock_keeps_the_new_key() {
    let f = fx();
    f.keychain(Some(&f.key()));
    let seen = keychain::changes(&f.path);
    set_biometric_pref(true).unwrap();
    f.change().unwrap();
    assert!(keychain::turn_off_unless_changing(&f.path, seen).is_none());
    assert!(f.touch_id() && std::fs::read(f.switch("keychain/item")).unwrap() == f.key());
    assert!(keychain::turn_off_unless_changing(&f.path, keychain::changes(&f.path)).is_some() && !f.touch_id());
}

#[test]
fn a_lock_file_that_was_replaced_is_not_taken_for_the_lock() {
    let f = fx();
    let lock_file = f.path.with_file_name("muya-ssh-vault.lock");
    f.on("pause-lock-opened");
    let save = start({ let (s, p) = (f.store.clone(), f.path.clone()); move || adds(s, p, "mine".into()) });
    f.reached("lock-opened");
    std::fs::remove_file(&lock_file).unwrap();
    let holder = Holder::new(&lock_file);
    f.off("pause-lock-opened");
    // It waits for the lock on the new file, as if it had opened that one.
    assert!(save.recv_timeout(Duration::from_millis(500)).is_err());
    drop(holder);
    ends(&save).unwrap();
    assert_eq!(f.labels(OLD), ["one", "two", "mine"]);
}

/// Without its file the lock keeps nobody out, so the save that has it gives up before it replaces the vault.
#[test]
fn a_save_whose_lock_file_was_removed_does_not_replace_the_vault() {
    let f = fx();
    let lock_file = f.path.with_file_name("muya-ssh-vault.lock");
    for taken_by_another in [false, true] {
        f.on("pause-P2");
        let before = f.bytes();
        let save = start({ let (s, p) = (f.store.clone(), f.path.clone()); move || adds(s, p, "mine".into()) });
        f.reached("P2");
        std::fs::remove_file(&lock_file).unwrap();
        let holder = taken_by_another.then(|| Holder::new(&lock_file));
        f.off("reached-P2");
        f.off("pause-P2");
        assert_eq!(fails(ends(&save)), process_lock::BUSY);
        assert_eq!((f.bytes(), f.data().credentials.len()), (before, 2));
        drop(holder);
    }
    f.add("later").unwrap();
    assert_eq!(f.labels(OLD), ["one", "two", "later"]);
    assert!(f.leftovers().is_empty(), "{:?}", f.leftovers());
}

#[test]
fn a_damaged_marker_is_kept_beside_the_new_one() {
    let f = fx();
    let marker = f.path.with_file_name("muya-ssh-vault.superseded.json");
    let aside = f.path.with_file_name("muya-ssh-vault.superseded.damaged.json");
    std::fs::write(&marker, "{damaged").unwrap();
    // A reader changes nothing.
    assert!(!credstore_file_facts().earlier_password && marker.exists());
    assert!(f.change().unwrap().notes.is_empty());
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{damaged");
    let entries = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&marker).unwrap()).unwrap()["superseded"].as_array().unwrap().len();
    assert_eq!(entries(), 1);
    std::fs::remove_file(&aside).unwrap();
    change::change_at(&f.path, &f.store, NEW, "third").unwrap();
    assert!(!aside.exists() && entries() == 2);
    // One that cannot be read at all is not replaced, and the operator is told.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o000)).unwrap();
    let notes = change::change_at(&f.path, &f.store, "third", "fourth").unwrap().notes;
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(notes.iter().any(|n| n.contains("could not note")), "{notes:?}");
    assert_eq!(entries(), 2);
    assert!(!credstore_file_facts().earlier_password);
    assert_eq!(entries(), 3, "written once it can be read");
}
