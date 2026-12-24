//! Where a process came from, also after its parents are gone. Everything that stems from one launchd job shares a coalition, through
//! fork, exec and setsid; launchd gives each of its own jobs another one.

use crate::broker::parent_of;

/// `proc_uniqidentifierinfo` of <sys/proc_info.h>. Numbers only grow and are never used twice.
#[repr(C)]
#[derive(Default)]
struct Unique {
    uuid: [u8; 16],
    id: u64,
    parent: u64,
    versions: [i32; 2],
    reserved: [u64; 2],
}
/// `proc_pidcoalitioninfo`.
#[repr(C)]
#[derive(Default)]
struct Coalition {
    ids: [u64; 2],
    reserved: [u64; 3],
}

fn info<T: Default>(pid: i32, flavor: libc::c_int) -> Option<T> {
    let mut i = T::default();
    let size = std::mem::size_of::<T>() as libc::c_int;
    // SAFETY: plain data, and the buffer has the size that is passed.
    let n = unsafe { libc::proc_pidinfo(pid, flavor, 0, (&mut i as *mut T).cast(), size) };
    (n == size).then_some(i)
}

/// The number the kernel gave this process.
pub(crate) fn number(pid: i32) -> Option<u64> {
    identity(pid).map(|(number, _)| number)
}

/// The number and the version (`p_idversion`, which a socket's audit token carries too).
pub(crate) fn identity(pid: i32) -> Option<(u64, i32)> {
    info::<Unique>(pid, 17).map(|u| (u.id, u.versions[0]))
}

fn coalition(pid: i32) -> Option<u64> {
    info::<Coalition>(pid, 20).map(|c| c.ids[0])
}

fn has_terminal(pid: i32) -> bool {
    // SAFETY: plain data, and the buffer has the size that is passed.
    let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut i as *mut libc::proc_bsdinfo).cast(), size) };
    n == size && i.e_tdev != u32::MAX
}

/// `chain` (a process and what is above it) hangs on nothing: its top was adopted by launchd, stems from the same job as this process
/// and is younger than `first`, and nobody sits at a terminal in it, as in tmux.
pub(crate) fn cut_loose(chain: &[i32], first: u64) -> bool {
    let Some(top) = chain.last().copied() else { return false };
    top != std::process::id() as i32
        && parent_of(top) == Some(1)
        && number(top).is_some_and(|n| n > first)
        && coalition(top) == coalition(std::process::id() as i32)
        && !chain.iter().any(|p| has_terminal(*p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::ancestors_via;

    #[test]
    fn an_orphan_is_cut_loose_only_when_it_is_younger() {
        let me = number(std::process::id() as i32).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        // Adopted first, then another program: that is what makes the original parent unknown.
        let script = "fork && exit; setsid; fork && exit; sleep 1; open(F, '>', $ARGV[0]); print F $$; close F; exec '/bin/sleep', '20'";
        let quiet = || std::process::Stdio::null();
        assert!(std::process::Command::new("/usr/bin/perl").args(["-MPOSIX", "-e", script]).arg(&file).stdout(quiet()).stderr(quiet()).status().unwrap().success());
        std::thread::sleep(std::time::Duration::from_secs(2));
        let pid: i32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
        let chain = ancestors_via(pid, parent_of);
        assert_eq!(chain, [pid]);
        assert!(cut_loose(&chain, me) && !cut_loose(&chain, u64::MAX));
        // SAFETY: the process started above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }

    #[test]
    fn a_process_with_its_parents_and_an_app_of_its_own_are_not() {
        let mut c = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        assert!(!cut_loose(&ancestors_via(c.id() as i32, parent_of), 0));
        c.kill().unwrap();
        c.wait().unwrap();
        // The Dock is started by launchd itself.
        if let Some(dock) = std::process::Command::new("/usr/bin/pgrep").args(["-x", "Dock"]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next()?.parse().ok()) {
            assert!(!cut_loose(&[dock], 0));
        }
    }
}
