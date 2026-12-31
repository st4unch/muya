//! docs/prd-vault-change-password.md §3, the criteria that need no daemon. Every test has its own folder with its own switches.

use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod overlap;

thread_local! {
    pub(super) static DERIVATIONS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const OLD: &str = "old password";
const NEW: &str = "new password";
const MISSING_KEY: &str = "could not be found";

struct Fx {
    dir: tempfile::TempDir,
    path: PathBuf,
    store: Arc<CredStore>,
}

fn use_folder(path: &Path) {
    TEST_STORE_PATH.with(|p| *p.borrow_mut() = Some(path.to_owned()));
}

/// An open store with one entry of every kind, sealed under `OLD`.
fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("muya-ssh-vault.enc");
    std::fs::create_dir(files::hooks::dir(&path)).unwrap();
    use_folder(&path);
    init_at(&path, OLD.as_bytes()).unwrap();
    let mut u = unlock_at(&path, OLD.as_bytes()).unwrap();
    // The second credential has the shape classic wrote before `group` and `description` existed.
    u.data = serde_json::from_str(
        r#"{"version":1,"newer_map":{"b":[1,2],"a":1.5},
            "credentials":[
              {"id":"1","label":"one","username":"u","secretKind":"password","secret":"s-one","description":"d","group":"g"},
              {"id":"2","label":"two","username":"","secretKind":"key","secret":"s-two","keyPassphrase":"pp"}],
            "gateway_oauth":{"x":"tx","y":"ty","z":"tz"},
            "model_providers":{"p":{"key":"k","headers":{"h":"v"},"keepWhileLocked":true,"newer":true}}}"#,
    )
    .unwrap();
    seal_to_path(&path, &u.key, &u.kdf, &u.data).unwrap();
    Fx { dir, path, store: Arc::new(CredStore(Mutex::new(Some(u)))) }
}

impl Fx {
    fn switch(&self, name: &str) -> PathBuf {
        files::hooks::dir(&self.path).join(name)
    }
    fn on(&self, name: &str) {
        std::fs::write(self.switch(name), "").unwrap();
    }
    fn off(&self, name: &str) {
        std::fs::remove_file(self.switch(name)).unwrap();
    }
    fn reached(&self, point: &str) {
        let end = Instant::now() + Duration::from_secs(30);
        while !self.switch(&format!("reached-{point}")).exists() {
            assert!(Instant::now() < end, "{point} was not reached");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.path).unwrap()
    }
    fn change(&self) -> Result<Changed, String> {
        change::change_at(&self.path, &self.store, OLD, NEW)
    }
    fn lock(&self) {
        lock_store(&self.store).unwrap();
    }
    fn data(&self) -> StoreData {
        self.store.0.lock().unwrap().as_ref().unwrap().data.clone()
    }
    fn opens(&self, password: &str) -> bool {
        unlock_at(&self.path, password.as_bytes()).is_ok()
    }
    fn labels(&self, password: &str) -> Vec<String> {
        unlock_at(&self.path, password.as_bytes()).unwrap_or_else(|e| panic!("{e}")).data.credentials.into_iter().map(|c| c.label).collect()
    }
    fn add(&self, label: &str) -> Result<(), String> {
        add_credential_at(&self.store, &self.path, label.into(), String::new(), "token".into(), "value".into()).map(|_| ())
    }
    /// The change on a thread of its own, stopped at `point`.
    fn change_until(&self, point: &str) -> std::thread::JoinHandle<Result<Changed, String>> {
        self.on(&format!("pause-{point}"));
        let (path, store) = (self.path.clone(), self.store.clone());
        let running = std::thread::spawn(move || change::change_at(&path, &store, OLD, NEW));
        self.reached(point);
        running
    }
    /// What another copy of Muya with the same or another password does.
    fn other(&self, password: &str) -> CredStore {
        CredStore(Mutex::new(Some(unlock_at(&self.path, password.as_bytes()).unwrap())))
    }
    fn keychain(&self, key: Option<&[u8]>) {
        std::fs::create_dir(self.switch("keychain")).unwrap();
        if let Some(key) = key {
            std::fs::write(self.switch("keychain/item"), key).unwrap();
        }
    }
    fn touch_id(&self) -> bool {
        biometric_available_at(&files::beside(&self.path, files::PREFS))
    }
    fn keychain_calls(&self) -> String {
        std::fs::read_to_string(self.switch("keychain/calls")).unwrap_or_default()
    }
    fn key(&self) -> Vec<u8> {
        self.store.0.lock().unwrap().as_ref().unwrap().key.to_vec()
    }
    fn leftovers(&self) -> Vec<String> {
        let names = std::fs::read_dir(self.dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        names.filter(|n| n.starts_with('.')).collect()
    }
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

#[track_caller]
fn fails<T>(r: Result<T, String>) -> String {
    r.err().expect("this must be refused")
}

// AC1
#[test]
fn change_password_old_fails_new_opens_every_entry_kept() {
    let f = fx();
    let before = f.data();
    let fields = |bytes: &[u8]| {
        let v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let names = |v: &serde_json::Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        (names(&v), names(&v["kdf"]), v["magic"].clone(), v["version"].clone(), v["kdf"]["m"].clone(), v["kdf"]["t"].clone(), v["kdf"]["p"].clone())
    };
    let envelope = f.bytes();
    let changed = f.change().unwrap();
    assert!(changed.unlocked && changed.notes.is_empty() && changed.touch_id.is_none(), "{:?}", changed.notes);
    assert!(!f.opens(OLD));
    let after = unlock_at(&f.path, NEW.as_bytes()).unwrap();
    assert!(after.data == before, "an entry changed");
    assert_eq!((after.data.gateway_oauth.len(), after.data.model_providers.len(), after.data.other.len()), (3, 1, 1));
    assert_eq!(fields(&f.bytes()), fields(&envelope));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&f.path).unwrap().permissions().mode() & 0o777, 0o600);
    // The open store has the new key: its next save opens with the new password only.
    f.add("later").unwrap();
    assert!(!f.opens(OLD));
    assert_eq!(f.labels(NEW), ["one", "two", "later"]);
    // Classic's command is the same routine.
    block(credstore_rekey(NEW.into(), "third".into(), &f.store)).unwrap();
    assert!(!f.opens(NEW) && f.opens("third"));
}

// AC4
#[test]
fn refusals_before_the_commit_change_nothing() {
    let f = fx();
    let before = f.bytes();
    let derivations = || DERIVATIONS.with(|n| n.get());
    for _ in 0..3 {
        assert!(fails(change::change_at(&f.path, &f.store, "wrong", NEW)).contains("decryption failed"));
    }
    let count = derivations();
    for blank in ["", "  ", "\t\n"] {
        assert_eq!(fails(change::change_at(&f.path, &f.store, OLD, blank)), "Choose a new master password.");
    }
    assert_eq!(fails(change::change_at(&f.path, &f.store, OLD, OLD)), "The new password is the same as the current one.");
    assert_eq!(derivations(), count, "a refusal of the new password costs nothing");
    assert_eq!(f.bytes(), before);
    f.change().unwrap();
    assert!(f.opens(NEW));
}

// AC6. The control: with the commit taken from what was read before P1, this fails.
#[test]
fn a_save_racing_the_change_is_neither_lost_nor_sealed_under_the_old_key() {
    let f = fx();
    let running = f.change_until("P1");
    f.add("raced").unwrap();
    f.off("pause-P1");
    running.join().unwrap().unwrap();
    assert!(!f.opens(OLD));
    assert_eq!(f.labels(NEW), ["one", "two", "raced"]);
}

// AC7
#[test]
fn a_change_refuses_when_the_file_and_memory_differ() {
    let f = fx();
    add_credential_at(&f.other(OLD), &f.path, "theirs".into(), String::new(), "token".into(), "v".into()).unwrap();
    let before = f.bytes();
    assert_eq!(fails(f.change()), "The store file and the open store differ, so the password was not changed. Copy anything you still need, then lock the store, unlock it, check your entries and try again.");
    assert_eq!(f.bytes(), before);
    assert_eq!(f.data().credentials.len(), 2, "the open store is left alone");
    f.lock();
    block(credstore_unlock(OLD.into(), &f.store)).unwrap();
    f.change().unwrap();
    assert_eq!(f.labels(NEW), ["one", "two", "theirs"]);
}

/// Two changes at once: the later one sees another salt than it derived for.
#[test]
fn a_change_overtaken_by_another_change_is_refused() {
    let f = fx();
    let running = f.change_until("P1");
    f.off("pause-P1");
    let second = change::change_at(&f.path, &f.store, OLD, "third");
    let first = running.join().unwrap();
    assert!(first.is_ok() != second.is_ok(), "exactly one change counts");
    assert_eq!((f.opens(OLD), f.opens(NEW), f.opens("third")), (false, first.is_ok(), second.is_ok()));
}

// AC8
#[test]
fn a_refused_save_keeps_the_store_open_and_the_entries_in_memory() {
    let f = fx();
    let other = f.other(OLD);
    change::change_at(&f.path, &other, OLD, NEW).unwrap();
    let (file, memory) = (f.bytes(), f.data());
    let refused = |text: &str| {
        let on_disk = f.bytes();
        assert_eq!(fails(f.add("mine")), text);
        assert!(is_unlocked(&f.store) && f.data() == memory);
        assert_eq!(f.bytes(), on_disk);
        // The words "locked store" would turn into another message on the way to the app.
        assert!(!text.to_lowercase().contains("locked"));
    };
    refused("The Password Store file was changed by another copy of Muya on this Mac. Your last edit was not saved. Copy anything you still need, then lock the store and unlock it again.");
    assert_eq!(f.bytes(), file);
    for broken in ["", "not a vault", r#"{"magic":"OTHER","version":1}"#] {
        std::fs::write(&f.path, broken).unwrap();
        refused("The Password Store file cannot be read or is not a Muya vault. It was left as it is and your last edit was not saved. Copy anything you still need.");
    }
    std::fs::remove_file(&f.path).unwrap();
    // Creating a store now would replace the last copy of the entries.
    assert!(fails(block(credstore_init("other".into(), &f.store))).contains("is open"));
    assert!(!f.path.exists());
    f.add("mine").unwrap();
    assert_eq!(f.labels(OLD), ["one", "two", "mine"]);
}

// AC9: one test per path that saves.
fn restores_memory(edit: impl Fn(&Fx) -> Result<(), String>) {
    let f = fx();
    let before = f.data();
    for step in ["fail-write", "fail-rename"] {
        f.on(step);
        let file = f.bytes();
        fails(edit(&f));
        assert!(f.data() == before, "memory after {step}");
        assert_eq!(f.bytes(), file, "file after {step}");
        assert!(f.leftovers().is_empty(), "{:?}", f.leftovers());
        f.off(step);
    }
    // After the rename nothing is a failure.
    f.on("fail-folder-sync");
    edit(&f).unwrap();
    assert!(f.data() != before);
    assert!(unlock_at(&f.path, OLD.as_bytes()).unwrap().data == f.data());
}

fn input(id: Option<&str>) -> CredInput {
    CredInput { id: id.map(Into::into), label: "new".into(), username: "n".into(), secret_kind: "token".into(), secret: Zeroizing::new("n".into()), description: String::new(), group: "n".into(), key_passphrase: None }
}

#[test]
fn a_failed_write_restores_memory_add() {
    restores_memory(|f| credstore_cred_upsert(input(None), &f.store).map(|_| ()));
}

#[test]
fn a_failed_write_restores_memory_edit() {
    restores_memory(|f| credstore_cred_upsert(input(Some("2")), &f.store).map(|_| ()));
}

#[test]
fn a_failed_write_restores_memory_remove() {
    restores_memory(|f| credstore_cred_remove("1".into(), &f.store));
}

#[test]
fn a_failed_write_restores_memory_import_key() {
    restores_memory(|f| {
        std::fs::write(f.dir.path().join("id"), "key").unwrap();
        credstore_import_key("k".into(), "u".into(), f.dir.path().join("id").display().to_string(), &f.store).map(|_| ())
    });
}

#[test]
fn a_failed_write_restores_memory_import_secret() {
    restores_memory(|f| {
        std::fs::write(f.dir.path().join("s"), "secret").unwrap();
        let from = f.dir.path().join("s").display().to_string();
        credstore_import_secret("s".into(), String::new(), "token".into(), String::new(), String::new(), from, &f.store).map(|_| ())
    });
}

#[test]
fn a_failed_write_restores_memory_agent_add() {
    restores_memory(|f| add_credential(&f.store, "a".into(), String::new(), "token".into(), "v".into()).map(|_| ()));
}

#[test]
fn a_failed_write_restores_memory_agent_update() {
    restores_memory(|f| edit_credential(&f.store, "one", CredEdit { value: Some("v".into()), new_name: Some("uno".into()), ..Default::default() }).map(|_| ()));
}

#[test]
fn a_failed_write_restores_memory_provider_set() {
    restores_memory(|f| model_secret_set(&f.store, "p", None).map(|_| ()));
    restores_memory(|f| model_secret_set(&f.store, "q", Some(ModelSecret::default())).map(|_| ()));
}

#[test]
fn a_failed_write_restores_memory_oauth_set() {
    restores_memory(|f| gateway_oauth_set(&f.store, "x", None));
    restores_memory(|f| gateway_oauth_set(&f.store, "x", Some(Zeroizing::new("other".into()))));
}

// AC10
#[test]
fn an_unlock_overtaken_by_a_change_never_installs_the_old_key() {
    let unlock = |f: &Fx, touch_id: bool| {
        f.on("pause-unlock-read");
        let (path, store) = (f.path.clone(), f.store.clone());
        let running = std::thread::spawn(move || {
            use_folder(&path);
            if touch_id { block(credstore_unlock_biometric(None, &store)) } else { block(credstore_unlock(OLD.into(), &store)) }
        });
        f.reached("unlock-read");
        running
    };
    // The old password: refused on the second reading.
    let f = fx();
    f.lock();
    let running = unlock(&f, false);
    f.change().unwrap();
    f.off("pause-unlock-read");
    assert!(fails(running.join().unwrap()).contains("decryption failed"));
    assert!(!is_unlocked(&f.store) && f.opens(NEW));

    // Touch ID: the key the change wrote opens the store on the second reading.
    let f = fx();
    f.keychain(Some(&f.key()));
    set_biometric_pref(true).unwrap();
    f.lock();
    let running = unlock(&f, true);
    assert!(matches!(f.change().unwrap().touch_id, Some(Ok(()))));
    f.off("pause-unlock-read");
    running.join().unwrap().unwrap();
    f.add("later").unwrap();
    assert!(!f.opens(OLD));
    assert_eq!(f.labels(NEW), ["one", "two", "later"]);

    // The same before the new key is there: refused, and Touch ID is left alone.
    let f = fx();
    let old_key = f.key();
    f.keychain(Some(&old_key));
    set_biometric_pref(true).unwrap();
    f.lock();
    let running = unlock(&f, true);
    f.change().unwrap();
    std::fs::write(f.switch("keychain/item"), &old_key).unwrap();
    f.off("pause-unlock-read");
    assert!(fails(running.join().unwrap()).contains("decryption failed"));
    assert!(!is_unlocked(&f.store) && f.touch_id() && f.switch("keychain/item").exists());

    // An ordinary save of another copy in between: its entry is not lost to the next save.
    let f = fx();
    let other = f.other(OLD);
    f.lock();
    let running = unlock(&f, false);
    add_credential_at(&other, &f.path, "theirs".into(), String::new(), "token".into(), "v".into()).unwrap();
    f.off("pause-unlock-read");
    running.join().unwrap().unwrap();
    assert_eq!(f.data().credentials.len(), 3);
}

/// Another process with the record lock on `file`, until the answer is dropped.
struct Holder(i32);

impl Holder {
    fn new(file: &Path) -> Self {
        let name = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        let mut ready = [0i32; 2];
        // SAFETY: the child of a process with threads may only make async-signal-safe calls, and these are.
        unsafe {
            assert_eq!(libc::pipe(ready.as_mut_ptr()), 0);
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                let fd = libc::open(name.as_ptr(), libc::O_WRONLY | libc::O_CREAT, 0o600);
                let mut lock: libc::flock = std::mem::zeroed();
                lock.l_type = libc::F_WRLCK as _;
                if libc::fcntl(fd, libc::F_SETLK, &lock) != 0 {
                    libc::_exit(1);
                }
                libc::write(ready[1], b"r".as_ptr().cast(), 1);
                // Not for ever, should the test die.
                libc::sleep(60);
                libc::_exit(0);
            }
            libc::close(ready[1]);
            let mut byte = 0u8;
            assert_eq!(libc::read(ready[0], (&raw mut byte).cast(), 1), 1, "the other process has the lock");
            libc::close(ready[0]);
            Self(pid)
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        // SAFETY: our own child, waited for once.
        unsafe {
            libc::kill(self.0, libc::SIGKILL);
            libc::waitpid(self.0, std::ptr::null_mut(), 0);
        }
    }
}

// AC12
#[test]
fn the_process_lock_tells_busy_unsupported_and_broken_apart() {
    let f = fx();
    let lock_file = f.path.with_file_name("muya-ssh-vault.lock");
    let before = f.bytes();
    let holder = Holder::new(&lock_file);
    // Readers go on while a saver waits.
    let started = Instant::now();
    std::thread::scope(|s| {
        let saver = s.spawn(|| (f.add("waits"), started.elapsed()));
        std::thread::sleep(Duration::from_millis(300));
        let asked = Instant::now();
        assert_eq!(secret_for_ref(&f.store, "one").unwrap().as_str(), "s-one");
        assert!(asked.elapsed() < Duration::from_millis(500), "a read waited {:?}", asked.elapsed());
        let (saved, after) = saver.join().unwrap();
        assert_eq!(fails(saved), process_lock::BUSY);
        assert!((Duration::from_secs(2)..Duration::from_secs(8)).contains(&after), "gave up after {after:?}");
    });
    assert_eq!(fails(f.change()), process_lock::BUSY);
    assert!(!process_lock::BUSY.to_lowercase().contains("locked"));
    assert_eq!((f.bytes(), f.data().credentials.len()), (before.clone(), 2));
    // Released within the limit: the save succeeds.
    std::thread::scope(|s| {
        let saver = s.spawn(|| f.add("waited"));
        std::thread::sleep(Duration::from_millis(200));
        drop(holder);
        saver.join().unwrap().unwrap();
    });
    assert_eq!(f.labels(OLD), ["one", "two", "waited"]);

    // Any other error is named.
    f.on("fail-lock-broken");
    let before = f.bytes();
    let text = fails(f.add("broken"));
    assert!(text.contains(&std::io::Error::from_raw_os_error(libc::EIO).to_string()), "{text}");
    assert_eq!(fails(f.change()), text);
    assert_eq!(f.bytes(), before);
    f.off("fail-lock-broken");

    // No record locks here: a save goes on, a change says so.
    f.on("fail-lock-unsupported");
    f.add("no locks").unwrap();
    assert!(f.change().unwrap().notes.iter().any(|n| n.contains("no file locks")));
    assert!(f.opens(NEW));

    // Two writers in that state: a temporary name each, and none is left by one that fails.
    let mut names = std::collections::HashSet::new();
    f.on("fail-rename");
    for _ in 0..2 {
        f.on("pause-P2");
        std::thread::scope(|s| {
            let saver = s.spawn(|| f.add("temporary"));
            f.reached("P2");
            assert!(names.insert(f.leftovers()));
            f.off("reached-P2");
            f.off("pause-P2");
            fails(saver.join().unwrap());
        });
    }
    assert!(names.iter().all(|n| n.len() == 1 && n[0] != files::TEMPORARY), "{names:?}");
    assert!(f.leftovers().is_empty(), "{:?}", f.leftovers());
}

// AC13
#[test]
fn a_failure_at_each_step_leaves_exactly_one_password_valid() {
    for step in ["write", "sync", "read-back", "rename"] {
        let f = fx();
        let before = f.bytes();
        f.on(&format!("fail-{step}"));
        fails(f.change());
        assert_eq!(f.bytes(), before, "{step}");
        assert!(f.opens(OLD) && !f.opens(NEW), "{step}");
        assert!(f.leftovers().is_empty(), "{step}: {:?}", f.leftovers());
        assert!(!f.path.with_file_name("muya-ssh-vault.superseded.json").exists(), "{step}");
        // Memory still has the old key.
        f.off(&format!("fail-{step}"));
        f.add("after").unwrap();
        assert_eq!(f.labels(OLD), ["one", "two", "after"], "{step}");
    }

    let f = fx();
    let victim = f.dir.path().join("victim");
    std::fs::write(&victim, "untouched").unwrap();
    std::os::unix::fs::symlink(&victim, files::beside(&f.path, files::TEMPORARY)).unwrap();
    f.change().unwrap();
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
    assert!(!std::fs::symlink_metadata(&f.path).unwrap().is_symlink());
    assert!(f.opens(NEW) && !f.opens(OLD));

    let f = fx();
    f.on("fail-folder-sync");
    let changed = f.change().unwrap();
    assert_eq!(changed.notes.len(), 1, "{:?}", changed.notes);
    assert!(f.opens(NEW) && !f.opens(OLD));
    f.add("after").unwrap();
    assert_eq!(f.labels(NEW), ["one", "two", "after"]);
}

// AC15
#[test]
fn the_keychain_never_decides_the_outcome_of_a_change() {
    // Refusing: Touch ID is off afterwards, with a reason.
    let f = fx();
    f.keychain(None);
    f.on("fail-keychain-store");
    set_biometric_pref(true).unwrap();
    let changed = f.change().unwrap();
    assert!(changed.touch_id.unwrap().unwrap_err().contains("entitlement"));
    assert!(changed.notes.is_empty(), "a missing key is no problem: {:?}", changed.notes);
    assert!(!f.touch_id() && f.opens(NEW) && !f.switch("keychain/item").exists());
    // The stand-in says it as macOS does.
    assert!(fails(keychain::load_key(&f.path, None)).contains(MISSING_KEY));
    keychain::delete_key(&f.path).unwrap();

    // The old key cannot be deleted either: only a note.
    let f = fx();
    f.keychain(Some(&f.key()));
    f.on("fail-keychain-store");
    f.on("fail-keychain-delete");
    set_biometric_pref(true).unwrap();
    let changed = f.change().unwrap();
    assert!(changed.touch_id.unwrap().is_err() && !f.touch_id());
    assert!(changed.notes.len() == 1 && changed.notes[0].starts_with("The Touch ID key could not be deleted"), "{:?}", changed.notes);

    // Working: only the new key is there and it opens the store, which was locked during the change.
    let f = fx();
    f.keychain(Some(&f.key()));
    set_biometric_pref(true).unwrap();
    f.lock();
    let changed = f.change().unwrap();
    assert!(!changed.unlocked && matches!(changed.touch_id, Some(Ok(()))));
    assert!(f.touch_id() && !is_unlocked(&f.store));
    block(credstore_unlock_biometric(None, &f.store)).unwrap();
    assert_eq!(std::fs::read(f.switch("keychain/item")).unwrap(), f.key());

    // Off: not one call.
    let f = fx();
    f.keychain(Some(&f.key()));
    assert!(f.change().unwrap().touch_id.is_none());
    assert_eq!(f.keychain_calls(), "");
}

// AC16, without the text, which the daemon gives.
#[test]
fn a_stale_touch_id_key_is_removed_unless_an_older_file_came_back() {
    let f = fx();
    let old_file = f.bytes();
    f.keychain(Some(&f.key()));
    f.change().unwrap();
    f.lock();
    set_biometric_pref(true).unwrap();
    assert!(fails(block(credstore_unlock_biometric(None, &f.store))).contains("decryption failed"));
    assert!(!f.touch_id() && !f.switch("keychain/item").exists());

    let new_key = unlock_at(&f.path, NEW.as_bytes()).unwrap().key.to_vec();
    std::fs::write(f.switch("keychain/item"), &new_key).unwrap();
    set_biometric_pref(true).unwrap();
    std::fs::write(&f.path, &old_file).unwrap();
    assert!(fails(block(credstore_unlock_biometric(None, &f.store))).contains("decryption failed"));
    assert!(f.touch_id() && f.switch("keychain/item").exists());
}

// AC17, the part of the file.
#[test]
fn a_marker_that_could_not_be_written_is_written_later() {
    let f = fx();
    let old_file = f.bytes();
    f.on("fail-marker");
    assert!(f.change().unwrap().notes.iter().any(|n| n.contains("could not note")));
    let marker = f.path.with_file_name("muya-ssh-vault.superseded.json");
    assert!(!marker.exists());
    f.off("fail-marker");
    assert!(!credstore_file_facts().earlier_password);
    assert!(marker.exists(), "the status wrote it");

    std::fs::write(&f.path, old_file).unwrap();
    assert!(credstore_file_facts().earlier_password);
    f.lock();
    for i in 0..7 {
        let current = if i == 0 { OLD.into() } else { format!("p{i}") };
        change::change_at(&f.path, &f.store, &current, &format!("p{}", i + 1)).unwrap();
        assert!(!credstore_file_facts().earlier_password);
    }
    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap();
    assert_eq!(kept["superseded"].as_array().unwrap().len(), 5);
}

// AC21
#[test]
fn an_unknown_envelope_version_is_refused() {
    let f = fx();
    f.lock();
    let mut envelope: serde_json::Value = serde_json::from_slice(&f.bytes()).unwrap();
    for version in [0, 2, 9] {
        envelope["version"] = version.into();
        std::fs::write(&f.path, envelope.to_string()).unwrap();
        for e in [fails(block(credstore_unlock(OLD.into(), &f.store))), fails(f.change())] {
            assert!(e.contains(&format!("has format {version}")) && !e.to_lowercase().contains("locked"), "{e}");
        }
    }
    envelope["version"] = 1.into();
    std::fs::write(&f.path, envelope.to_string()).unwrap();
    block(credstore_unlock(OLD.into(), &f.store)).unwrap();
}

// AC22
#[test]
fn tests_cannot_reach_the_real_home_or_keychain() {
    // Without a folder of its own a test gets none.
    assert!(std::thread::spawn(|| default_store_path()).join().is_err());
    assert!(std::thread::spawn(|| vault_prefs_path()).join().is_err());
    let real = std::process::Command::new("/bin/sh").args(["-c", "eval echo ~$(/usr/bin/id -un)"]).output().unwrap();
    let real = PathBuf::from(String::from_utf8(real.stdout).unwrap().trim());
    assert!(std::panic::catch_unwind(|| files::refuse_real_home(&real)).is_err());

    let f = fx();
    files::refuse_real_home(f.dir.path());
    set_biometric_pref(true).unwrap();
    f.change().unwrap();
    for name in ["muya-ssh-vault.enc", "muya-ssh-vault.lock", "muya-ssh-vault.superseded.json", "muya-vault-prefs.json"] {
        assert!(f.dir.path().join(name).exists(), "{name} is in the test's folder");
    }
    // No Keychain of any kind until a test sets up the stand-in.
    assert!(keychain::store_key(&f.path, None, &[0; KEY_LEN], &[0; KEY_LEN]).is_err() && !keychain_item_visible().unwrap());
}
