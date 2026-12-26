//! Where a process came from, also after its parents are gone. Everything that stems from one launchd job shares a coalition, through
//! fork, exec and setsid; launchd gives each of its own jobs another one.

use crate::broker::{ancestors_via, parent_of};
use std::path::Path;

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
        let whole = chain.last().and_then(|top| parent_of(*top)).is_some_and(|above| above <= 1);
        // Twice the same: every parent was alive throughout, so none of them is a pid that was given out again.
        (whole && ancestors_via(pid, parent_of) == chain).then_some(chain)
    })
}

/// One of them carries the mark that every agent is started with. It outlives setsid, a new parent and a terminal of its own (tmux,
/// script). Leaving it out on purpose is possible, so its absence proves nothing.
pub(crate) fn marked(chain: &[i32]) -> bool {
    chain.iter().any(|p| crate::cli_version::env_of(*p, MARK).as_deref() == Some("1"))
}

/// `pid` is another process than the one that had `number`. One that has ended is not: it has no chain, and so no rights.
pub(crate) fn replaced(pid: i32, before: Option<u64>) -> bool {
    number(pid).is_some_and(|now| Some(now) != before)
}

/// Since when, and in which jobs of launchd, programs of agents were started. Kept in a file: such a program can outlive the daemon,
/// and the next daemon is another job. (The system does not show the mark of its own programs, such as /bin/sh.)
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Origin {
    /// Numbers start again when the Mac does.
    boot: String,
    /// The number of the first process of an agent. What is younger may stem from one.
    first: u64,
    jobs: Vec<u64>,
    /// Not in the file as it is here. It is tried again with the next agent.
    #[serde(skip)]
    unsaved: bool,
}

fn boot() -> Option<String> {
    let (mut b, mut len) = ([0u8; 64], 64usize);
    // SAFETY: the buffer is writable for the length passed.
    let rc = unsafe { libc::sysctlbyname(c"kern.bootsessionuuid".as_ptr(), b.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    let text = String::from_utf8_lossy(b.get(..len)?).trim_end_matches('\0').to_string();
    (rc == 0 && !text.is_empty()).then_some(text)
}

impl Origin {
    /// What an earlier daemon noted since the Mac was started.
    pub(crate) fn load(file: &Path) -> Option<Self> {
        let mut o: Self = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        o.jobs.truncate(MAX_JOBS);
        (Some(&o.boot) == boot().as_ref()).then_some(o)
    }

    /// Notes that the process `worker` of an agent was started.
    pub(crate) fn note(this: &mut Option<Self>, worker: i32, file: &Path) {
        let o = this.get_or_insert_with(|| Self { boot: boot().unwrap_or_default(), first: number(worker).unwrap_or(0), jobs: vec![], unsaved: true });
        if let Some(job) = coalition(std::process::id() as i32).filter(|j| !o.jobs.contains(j)) {
            o.jobs.insert(0, job);
            o.jobs.truncate(MAX_JOBS);
            o.unsaved = true;
        }
        if o.unsaved {
            let saved = serde_json::to_vec(o).map_err(|e| e.to_string()).and_then(|b| crate::fsutil::atomic_write(file, &b));
            o.unsaved = saved.is_err();
            if let Err(e) = saved {
                crate::debuglog::log(&format!("[background] the origin of agents was not saved: {e}"));
            }
        }
    }
}

/// Daemons since the Mac was started; more than anyone updates in that time.
const MAX_JOBS: usize = 256;

/// `chain` (a process and what is above it) hangs on nothing: its top was adopted by launchd, stems from a job that started agents and
/// is younger than the first of them, and nobody sits at a terminal in it, as in tmux.
pub(crate) fn cut_loose(chain: &[i32], origin: &Origin) -> bool {
    let Some(top) = chain.last().copied() else { return false };
    top != std::process::id() as i32
        && parent_of(top) == Some(1)
        && number(top).is_some_and(|n| n > origin.first)
        && coalition(top).is_some_and(|c| origin.jobs.contains(&c))
        && !chain.iter().any(|p| has_terminal(*p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pid that a program started here writes to `file`.
    fn pid_in(file: &Path) -> i32 {
        (0..800)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(25));
                std::fs::read_to_string(file).ok()?.strip_suffix('\n')?.parse().ok()
            })
            .expect("the program started")
    }

    fn since(first: u64) -> Origin {
        Origin { boot: boot().unwrap(), first, jobs: vec![coalition(std::process::id() as i32).unwrap()], unsaved: false }
    }

    #[test]
    fn a_program_of_the_system_in_between_does_not_hide_what_is_above() {
        // `login` belongs to root, asks no password for one's own user, and starts a terminal session.
        let dir = tempfile::tempdir().unwrap();
        let (leaf, file) = (dir.path().join("leaf"), dir.path().join("pid"));
        std::fs::write(&leaf, format!("#!/usr/bin/perl\nopen(F, '>', '{}'); print F \"$$\\n\"; close F; sleep 20;\n", file.display())).unwrap();
        std::fs::set_permissions(&leaf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let quiet = || std::process::Stdio::null();
        let mut c = std::process::Command::new("/usr/bin/script");
        c.args(["-q", "/dev/null", "/usr/bin/login", "-fpq", &std::env::var("USER").unwrap()]).arg(&leaf);
        let mut c = c.stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().unwrap();
        let pid = pid_in(&file);
        let chain = whole_chain(pid).unwrap();
        let hidden = chain.iter().any(|p| crate::cli_version::proc(*p).is_none());
        // SAFETY: the process started above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = (c.kill(), c.wait());
        assert!(hidden, "no process of another user is in {chain:?}");
        assert!(chain.contains(&(std::process::id() as i32)), "{chain:?} ends at login");
    }

    #[test]
    fn many_shells_inside_each_other_do_not_hide_what_is_above() {
        let script = "my $n = shift; for (1..$n) { my $p = fork; if ($p) { waitpid $p, 0; exit } } open(F, '>', $ARGV[0]); print F \"$$\\n\"; close F; sleep 20";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let mut c = std::process::Command::new("/usr/bin/perl").args(["-e", script, "90"]).arg(&file).spawn().unwrap();
        let pid = pid_in(&file);
        let chain = whole_chain(pid).unwrap();
        // SAFETY: the process started above; the ones over it end with it.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        c.wait().unwrap();
        assert!(chain.len() > 90 && chain.contains(&(std::process::id() as i32)), "{} of them", chain.len());
    }

    #[test]
    fn the_mark_is_seen_through_a_terminal_of_its_own_and_an_ended_process_has_no_chain() {
        // Its own copy: the system does not show the environment of its own programs.
        let me = std::env::current_exe().unwrap();
        let run = |mark: Option<&str>| {
            let mut c = std::process::Command::new("/usr/bin/script");
            c.args(["-q", "/dev/null"]).arg(&me).args(["--ignored", "--exact", "background::lineage::tests::waits"]);
            if let Some(m) = mark { c.env(MARK, m) } else { c.env_remove(MARK) };
            let mut c = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
            let started = |p: &i32| has_terminal(*p) && crate::cli_version::proc(*p).is_some_and(|p| p.argv.iter().any(|a| a.ends_with("::waits")));
            let kid = (0..800).find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(25));
                crate::cli_version::children(c.id() as i32).into_iter().find(started)
            });
            let kid = kid.expect("the copy started");
            let found = (has_terminal(kid), marked(&[kid]));
            // SAFETY: the process started above.
            unsafe { libc::kill(kid, libc::SIGKILL) };
            c.wait().unwrap();
            (found, kid)
        };
        let ((terminal, mark), kid) = run(Some("1"));
        assert!(terminal && mark);
        assert_eq!(run(None).0, (true, false));
        assert_eq!(run(Some("0")).0, (true, false), "a value nobody sets");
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
        assert!(cut_loose(&chain, &since(me)) && !cut_loose(&chain, &since(u64::MAX)));
        assert!(!cut_loose(&chain, &Origin { jobs: vec![], ..since(me) }), "of a job that started no agents");
        // The daemon after this one is another job: it reads what this one noted.
        let kept = dir.path().join("origin");
        let mut origin = None;
        std::fs::create_dir(&kept).unwrap(); // so that the first try fails
        Origin::note(&mut origin, std::process::id() as i32, &kept);
        assert!(origin.is_some() && Origin::load(&kept).is_none());
        std::fs::remove_dir(&kept).unwrap();
        Origin::note(&mut origin, std::process::id() as i32, &kept);
        let mut next = Origin::load(&kept).unwrap();
        next.jobs.insert(0, u64::MAX);
        assert!(Origin::load(&kept) == origin && cut_loose(&chain, &next));
        std::fs::write(&kept, serde_json::to_vec(&Origin { boot: "another".into(), ..next }).unwrap()).unwrap();
        assert_eq!(Origin::load(&kept), None, "numbers from before the Mac was started again");
        // SAFETY: the process started above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }

    #[test]
    fn a_pid_that_was_given_out_again_is_another_process() {
        let me = std::process::id() as i32;
        assert!(!replaced(me, number(me)) && replaced(me, number(me).map(|n| n + 1)) && replaced(me, None));
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let (pid, before) = (c.id() as i32, number(c.id() as i32));
        c.wait().unwrap();
        assert!(!replaced(pid, before), "one that has ended is judged by its chain");
    }

    #[test]
    fn a_process_with_its_parents_and_an_app_of_its_own_are_not() {
        let mut c = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        assert!(!cut_loose(&ancestors_via(c.id() as i32, parent_of), &since(0)));
        c.kill().unwrap();
        c.wait().unwrap();
        // The Dock is started by launchd itself.
        if let Some(dock) = std::process::Command::new("/usr/bin/pgrep").args(["-x", "Dock"]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next()?.parse().ok()) {
            assert!(!cut_loose(&[dock], &since(0)));
        }
    }
}
