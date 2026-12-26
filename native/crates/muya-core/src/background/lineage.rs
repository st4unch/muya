//! Where a process came from, also after its parents are gone. Everything that stems from one launchd job shares a coalition, through
//! fork, exec and setsid; launchd gives each of its own jobs another one.

use crate::broker::{ancestors_via, parent_of};

/// In the environment of every agent.
pub(crate) const MARK: &str = "MUYA_BACKGROUND";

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

/// `pid` and what is above it, up to launchd. None if one of them ended meanwhile, each time it was tried: what is above it is
/// then not known, and that must not read as "belongs to nobody".
pub(crate) fn whole_chain(pid: i32) -> Option<Vec<i32>> {
    (0..20).find_map(|_| {
        let chain = ancestors_via(pid, parent_of);
        chain.last().and_then(|top| parent_of(*top)).is_some_and(|above| above <= 1).then_some(chain)
    })
}

/// One of them carries the mark that every agent is started with. It outlives setsid, a new parent and a terminal of its own (tmux,
/// script). Leaving it out on purpose is possible, so its absence proves nothing.
pub(crate) fn marked(chain: &[i32]) -> bool {
    chain.iter().any(|p| crate::cli_version::env_of(*p, MARK).is_some())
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

    /// Starts `args`, and gives what runs below them under the name `leaf`.
    fn below(leaf: &str, args: &[&str]) -> (std::process::Child, i32) {
        let quiet = || std::process::Stdio::null();
        let c = std::process::Command::new(args[0]).args(&args[1..]).env(MARK, "1").stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().unwrap();
        for _ in 0..200 {
            let o = std::process::Command::new("/usr/bin/pgrep").args(["-f", &format!("^-?{leaf}( |$)")]).output().unwrap();
            if let Some(p) = String::from_utf8_lossy(&o.stdout).lines().next().and_then(|l| l.parse().ok()) {
                return (c, p);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{leaf} did not start");
    }

    #[test]
    fn a_program_of_the_system_in_between_does_not_hide_what_is_above() {
        // `login` belongs to root, asks no password for one's own user, and starts a terminal session.
        let dir = tempfile::tempdir().unwrap();
        let leaf = dir.path().join("leaf-login");
        std::fs::write(&leaf, "#!/usr/bin/perl\nsleep 20;\n").unwrap();
        std::fs::set_permissions(&leaf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let user = std::env::var("USER").unwrap();
        let (mut c, pid) = below("/usr/bin/perl .*leaf-login", &["/usr/bin/script", "-q", "/dev/null", "/usr/bin/login", "-fpq", &user, leaf.to_str().unwrap()]);
        let chain = whole_chain(pid).unwrap();
        // SAFETY: the process started above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = (c.kill(), c.wait());
        assert!(chain.contains(&(std::process::id() as i32)), "{chain:?} ends at login");
    }

    #[test]
    fn many_shells_inside_each_other_do_not_hide_what_is_above() {
        let script = "my $n = shift; for (1..$n) { my $p = fork; if ($p) { waitpid $p, 0; exit } } open(F, '>', $ARGV[0]); print F $$; close F; sleep 20";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let mut c = std::process::Command::new("/usr/bin/perl").args(["-e", script, "90"]).arg(&file).spawn().unwrap();
        let pid = (0..200).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            std::fs::read_to_string(&file).ok()?.parse::<i32>().ok()
        });
        let chain = whole_chain(pid.unwrap()).unwrap();
        // SAFETY: the process started above; the ones over it end with it.
        unsafe { libc::kill(pid.unwrap(), libc::SIGKILL) };
        c.wait().unwrap();
        assert!(chain.len() > 90 && chain.contains(&(std::process::id() as i32)), "{} of them", chain.len());
    }

    #[test]
    fn the_mark_is_seen_through_a_terminal_of_its_own_and_an_ended_process_has_no_chain() {
        // Its own copy: the system does not show the environment of its own programs.
        let me = std::env::current_exe().unwrap();
        let run = |mark: bool| {
            let mut c = std::process::Command::new("/usr/bin/script");
            c.args(["-q", "/dev/null"]).arg(&me).args(["--ignored", "--exact", "background::lineage::tests::waits"]);
            if mark { c.env(MARK, "1") } else { c.env_remove(MARK) };
            let mut c = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(700));
            let kid = crate::cli_version::children(c.id() as i32)[0];
            let found = (has_terminal(kid), marked(&[kid]));
            // SAFETY: the process started above.
            unsafe { libc::kill(kid, libc::SIGKILL) };
            c.wait().unwrap();
            (found, kid)
        };
        let ((terminal, mark), kid) = run(true);
        assert!(terminal && mark);
        assert_eq!(run(false).0, (true, false));
        assert_eq!(whole_chain(kid), None);
    }

    #[test]
    #[ignore = "started by the test above"]
    fn waits() {
        std::thread::sleep(std::time::Duration::from_secs(10));
    }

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
