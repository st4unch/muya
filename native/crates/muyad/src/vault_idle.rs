//! Auto-lock of the password store: after 15 minutes in which nobody used this Mac, the derived key is dropped (zeroized)
//! and the UI is told (`muya://vault-locked`).
//!
//! "Used" means the keyboard, mouse or trackpad in ANY app, not only in Muya (operator, 2026-12-23: the store locked while
//! they worked in another program with Muya behind it). macOS keeps that time for the whole computer, so it counts only
//! while this user owns the screen. The app's `vault.activity` pings still count, and are all there is when the system
//! gives no answer. A sleep as long as the limit locks as well: the wake-up key press would otherwise look like use.

use crate::Muyad;
use muya_core::credstore::{self, CredStore};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Classic's `IDLE_LOCK_MS`.
pub const DEFAULT_IDLE: Duration = Duration::from_secs(15 * 60);

/// When the store was last used by a person (unlock or an interaction ping), as milliseconds since `start`.
pub struct IdleClock {
    start: Instant,
    last_ms: AtomicU64,
    /// Idle time of the whole computer, if it is known and is this user's.
    system: fn() -> Option<Duration>,
}

impl IdleClock {
    pub fn new() -> Arc<Self> {
        // Tests cannot keep the operator's hands off the keyboard. This switch can only make the store lock sooner.
        Self::with_system(if std::env::var_os("MUYA_VAULT_IDLE_APP_ONLY").is_some() { || None } else { system_idle })
    }
    fn with_system(system: fn() -> Option<Duration>) -> Arc<Self> {
        Arc::new(Self { start: Instant::now(), last_ms: AtomicU64::new(0), system })
    }
    pub fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    /// Time since the last sign of a person: a ping of the app, or input anywhere on this Mac.
    pub fn idle_for(&self) -> Duration {
        let app = self.app_idle();
        (self.system)().map_or(app, |system| system.min(app))
    }
    fn app_idle(&self) -> Duration {
        Duration::from_millis((self.start.elapsed().as_millis() as u64).saturating_sub(self.last_ms.load(Ordering::Relaxed)))
    }
}

/// macOS's `HIDIdleTime`: nanoseconds since the last input. `None` when it cannot be read, or when another user has the screen.
fn system_idle() -> Option<Duration> {
    use std::ffi::{c_char, c_void};
    use std::os::unix::fs::MetadataExt;
    type Ref = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> Ref;
        fn IOServiceGetMatchingService(port: u32, matching: Ref) -> u32;
        fn IORegistryEntryCreateCFProperty(entry: u32, key: Ref, allocator: Ref, options: u32) -> Ref;
        fn IOObjectRelease(object: u32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: Ref, s: *const c_char, encoding: u32) -> Ref;
        fn CFGetTypeID(v: Ref) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(n: Ref, kind: isize, out: *mut c_void) -> u8;
        fn CFRelease(v: Ref);
    }
    const UTF8: u32 = 0x0800_0100;
    const SINT64: isize = 4;
    // SAFETY: getuid cannot fail.
    if std::fs::metadata("/dev/console").ok()?.uid() != unsafe { libc::getuid() } {
        return None;
    }
    // SAFETY: plain IOKit / CoreFoundation calls. IOServiceGetMatchingService consumes `matching`; every other object made
    // here is released once, and the number is read only after its type was checked.
    unsafe {
        let service = IOServiceGetMatchingService(0, IOServiceMatching(c"IOHIDSystem".as_ptr()));
        if service == 0 {
            return None;
        }
        let key = CFStringCreateWithCString(std::ptr::null(), c"HIDIdleTime".as_ptr(), UTF8);
        let value = if key.is_null() { key } else { IORegistryEntryCreateCFProperty(service, key, std::ptr::null(), 0) };
        let mut ns = 0i64;
        let ok = !value.is_null() && CFGetTypeID(value) == CFNumberGetTypeID() && CFNumberGetValue(value, SINT64, (&raw mut ns).cast()) != 0;
        for v in [key, value] {
            if !v.is_null() {
                CFRelease(v);
            }
        }
        IOObjectRelease(service);
        (ok && ns >= 0).then(|| Duration::from_nanos(ns as u64))
    }
}

/// `MUYA_VAULT_IDLE_SECS` (tests) or classic's 15 minutes.
pub fn configured_idle() -> Duration {
    std::env::var("MUYA_VAULT_IDLE_SECS").ok().and_then(|s| s.parse::<u64>().ok()).filter(|s| *s > 0).map(Duration::from_secs).unwrap_or(DEFAULT_IDLE)
}

/// One check: lock when unlocked and idle, or asleep, for at least `limit`. Returns true when it locked.
pub fn check(vault: &CredStore, clock: &IdleClock, asleep: Duration, limit: Duration, muyad: &Weak<Muyad>) -> bool {
    if !credstore::is_unlocked(vault) || clock.idle_for().max(asleep) < limit {
        return false;
    }
    if credstore::lock_store(vault).is_err() {
        return false;
    }
    if let Some(m) = muyad.upgrade() {
        if let Some(gateway) = m.gateway() { gateway.vault_locked(); }
        let _ = m.emit_event("muya://vault-locked", &serde_json::Value::Null);
    }
    true
}

/// Checks every minute (a quarter of the limit when that is shorter, for tests).
pub fn spawn(vault: Arc<CredStore>, clock: Arc<IdleClock>, limit: Duration, muyad: Weak<Muyad>) {
    let tick = Duration::from_secs(60).min(limit / 4).max(Duration::from_millis(100));
    let _ = std::thread::Builder::new().name("vault-idle".into()).spawn(move || {
        // `Instant` stands still while the Mac sleeps and the wall clock does not: the difference is the sleep.
        let (mut wall, mut awake) = (SystemTime::now(), Instant::now());
        loop {
            std::thread::sleep(tick);
            let asleep = wall.elapsed().unwrap_or_default().saturating_sub(awake.elapsed());
            (wall, awake) = (SystemTime::now(), Instant::now());
            check(&vault, &clock, asleep, limit, &muyad);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn aged(system: fn() -> Option<Duration>) -> IdleClock {
        IdleClock { start: Instant::now() - 20 * MIN, last_ms: AtomicU64::new(0), system }
    }

    #[test]
    fn work_in_another_app_is_use() {
        assert!(aged(|| Some(Duration::from_secs(3))).idle_for() < MIN, "Muya untouched for 20 minutes, the Mac in use");
        assert!(aged(|| Some(16 * MIN)).idle_for() >= 15 * MIN, "nobody at the Mac");
        assert!(aged(|| None).idle_for() >= 15 * MIN, "no answer from the system: the app's own clock counts");
        let c = aged(|| Some(16 * MIN));
        c.touch();
        assert!(c.idle_for() < MIN, "a ping of the app counts");
    }

    /// The same number as the system's own `ioreg` prints. Without a screen session there is no answer, the documented fallback.
    #[test]
    fn the_system_idle_time_is_the_one_ioreg_shows() {
        let Some(mine) = system_idle() else { return eprintln!("skipped: this user does not own the screen") };
        let out = std::process::Command::new("/usr/sbin/ioreg").args(["-c", "IOHIDSystem", "-r", "-d", "1"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let ns = text.lines().find_map(|l| l.split_once("\"HIDIdleTime\" = ")).unwrap().1.trim().parse::<u64>().unwrap();
        let theirs = Duration::from_nanos(ns);
        eprintln!("mine {mine:?}, ioreg {theirs:?}");
        // Someone may touch the keyboard between the two reads: then ioreg's number is the small one.
        assert!(theirs < Duration::from_secs(5) || theirs.abs_diff(mine) < Duration::from_secs(5), "{mine:?} {theirs:?}");
    }
}
