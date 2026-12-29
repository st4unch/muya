//! `muyad [--socket <path>] [--ptyd <path>] [--broker] [--scheduler]` — normally started by launchd (SMAppService
//! LaunchAgent, ProcessType=Interactive, ThrottleInterval=1; Faz 0 S2).

use crate as muyad;
use crate::ExtensionOpener;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

/// How long startup waits for ptyd before serving without it.
const PTYD_WAIT: Duration = Duration::from_secs(2);

fn arg(args: &[String], name: &str) -> Option<std::path::PathBuf> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from)
}

fn fail(msg: String) -> ! {
    eprintln!("muyad: {msg}");
    std::process::exit(1);
}

static TERM_PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

extern "C" fn on_term(_: libc::c_int) {
    let fd = TERM_PIPE.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        // Async-signal-safe: one byte to the watcher thread, which does the real work.
        unsafe { libc::write(fd, b"t".as_ptr().cast(), 1) };
    }
}

/// D18: `SIGTERM` writes `teardown_at`, then the default action runs, so the exit status launchd sees is unchanged.
fn on_sigterm_record_teardown(muyad: &std::sync::Arc<muyad::Muyad>) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return eprintln!("muyad: no SIGTERM pipe; teardown_at will not be written");
    }
    for fd in fds {
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    TERM_PIPE.store(fds[1], std::sync::atomic::Ordering::Relaxed);
    let weak = std::sync::Arc::downgrade(muyad);
    let read_fd = fds[0];
    let _ = std::thread::Builder::new().name("sigterm".into()).spawn(move || {
        let mut b = [0u8; 1];
        while unsafe { libc::read(read_fd, b.as_mut_ptr().cast(), 1) } != 1 {}
        if let Some(m) = weak.upgrade() {
            m.record_teardown();
        }
        eprintln!("muyad: SIGTERM: teardown recorded");
        // launchd ends a process that waits here for too long.
        muya_core::credstore::finish_changes_before_exit();
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::raise(libc::SIGTERM);
        }
    });
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_term as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
    }
}

pub fn run(open: Option<ExtensionOpener>) {
    // D17: first, before `--return-classic` or the MCP-helper refresh can write into a home.
    #[cfg(feature = "e2e")]
    muya_peer::refuse_real_home("muyad");
    let args: Vec<String> = std::env::args().collect();
    // One-shot mode, handled before anything binds a socket: the launcher restores classic when macOS is too old for Muya 5.
    if let Some(i) = args.iter().position(|a| a == "--return-classic") {
        let Some(app) = args.get(i + 1) else { fail("--return-classic needs the app bundle path".into()) };
        match muyad::switchover_host::return_classic_cli(app) {
            Ok(v) => {
                eprintln!("muyad: Muya Classic {v} restored");
                std::process::exit(0)
            }
            Err(e) => {
                eprintln!("muyad: could not restore Muya Classic: {e}");
                std::process::exit(1)
            }
        }
    }
    // The operator's "debug logging" switch (off by default) is the app's to set; a restarted daemon takes it up again.
    muya_core::debuglog::load_and_apply();
    // The MCP helper that `~/.claude.json` and the plugin point at lives at a fixed per-user path, outside the app. An update
    // replaced the app but never that copy, so agents kept a sidecar from the day Muya was first run. launchd restarts muyad
    // after every update, so refreshing here is "on launch and after an update". No-op outside a bundle (dev, tests).
    if let Ok(exe) = std::env::current_exe() {
        match muya_core::app_location::stable_mcp_binary(&exe) {
            Ok(p) => {
                eprintln!("muyad: MCP helper at {}", p.display());
                muya_core::agent_setup::start(&exe, &p);
            }
            Err(e) => eprintln!("muyad: MCP helper not refreshed: {e}"),
        }
    }
    let dir = || muya_peer::socket_dir().unwrap_or_else(|e| fail(format!("socket dir: {e}")));
    let socket = arg(&args, "--socket").unwrap_or_else(|| dir().join("muyad.sock"));
    let ptyd = arg(&args, "--ptyd").unwrap_or_else(|| dir().join("ptyd.sock"));

    // launchd may start muyad before ptyd is listening: give it a moment. If ptyd stays
    // unreachable (its LaunchAgent is not approved in Login Items, AC21) muyad does not exit: it
    // serves, answers every request that needs ptyd with a typed `NotApproved` error and links as
    // soon as ptyd appears (no restart).
    let muyad = muyad::Muyad::offline(&ptyd, &muya_proto::build_id(env!("CARGO_PKG_VERSION"), option_env!("MUYA_PRODUCT_VERSION")));
    // Before the first link: the handoff attempt latch lives here and a `started` attempt must be failed first (D19).
    let state_dir = arg(&args, "--state-dir").or_else(|| socket.parent().map(|p| if p.as_os_str().is_empty() { ".".into() } else { p.to_path_buf() }));
    if let Some(dir) = &state_dir {
        muyad.set_state_dir(dir);
    }
    #[cfg(feature = "test-hooks")]
    {
        let ms = |k: &str| std::time::Duration::from_millis(std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(0));
        muyad.set_test_hooks(muyad::TestHooks {
            disable_handoff: std::env::var_os("MUYA_TEST_DISABLE_HANDOFF").is_some(),
            disable_park: std::env::var_os("MUYA_TEST_DISABLE_PARK").is_some(),
            idle_gate_pause: ms("MUYA_TEST_IDLE_GATE_PAUSE_MS"),
            no_self_stale: std::env::var_os("MUYA_TEST_NO_SELF_STALE").is_some(),
            begin_skips_supervise: std::env::var_os("MUYA_TEST_BEGIN_SKIPS_SUPERVISE").is_some(),
            begin_exit_delay: ms("MUYA_TEST_BEGIN_EXIT_DELAY_MS"),
            upgrade_begin_delay: ms("MUYA_TEST_UPGRADE_BEGIN_DELAY_MS"),
            no_scrollback_key: std::env::var_os("MUYA_TEST_NO_SCROLLBACK_KEY").is_some(),
            disable_durable_restore: std::env::var_os("MUYA_TEST_DISABLE_DURABLE_RESTORE").is_some(),
            restore_cause: std::env::var("MUYA_TEST_RESTORE_CAUSE").ok(),
            restore_spawn_pause: ms("MUYA_TEST_RESTORE_SPAWN_PAUSE_MS"),
        });
        // O4 test: an unsigned test build verifies any same-user peer, so an impostor is simulated by refusing while a file exists.
        if let Some(gate) = std::env::var_os("MUYA_TEST_PTYD_REFUSE_WHILE").map(std::path::PathBuf::from) {
            muyad.set_ptyd_verifier(Box::new(move |s| if gate.exists() { Err("test hook: refused while the gate file exists".into()) } else { muyad::handoff_policy::verify_ptyd_peer(s) }));
        }
    }
    // AS8: the reboot opt-out is read from the app's preferences at each `restore.begin`.
    if let Some(home) = std::env::var_os("HOME") {
        muyad.set_prefs_path(&muyad::restore::prefs_path_in(std::path::Path::new(&home)));
    }
    muyad.start_persistence();
    on_sigterm_record_teardown(&muyad);
    let deadline = Instant::now() + PTYD_WAIT;
    loop {
        match muyad.ensure_link() {
            Ok(()) => break,
            Err(e) if muyad::is_ptyd_unavailable(&e) => {
                if Instant::now() >= deadline {
                    eprintln!("muyad: ptyd at {} is not reachable; serving without it ({e})", ptyd.display());
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            // Exiting here let launchd restart muyad every second while the peer stayed: serve unlinked and retry instead.
            Err(e) if muyad::is_ptyd_unverified(&e) => {
                eprintln!("muyad: ptyd at {}: {e}; serving unlinked, retrying with backoff", ptyd.display());
                muyad.retry_link_backoff();
                break;
            }
            Err(e) => fail(format!("ptyd at {}: {e}", ptyd.display())),
        }
    }
    if muyad.is_linked() {
        eprintln!(
            "muyad: re-adopted {} sessions in {} ms",
            muyad.sessions().len(),
            muyad.readopt_ms.lock().unwrap()
        );
    }

    // Opt-in during the transition: own the schedule timers (muya_core::schedules; the same lock
    // file as the Tauri window and the old `muya --scheduler` agent, so two can never both fire).
    let schedules = if args.iter().any(|a| a == "--scheduler") {
        let state = muya_core::schedules::ScheduleState::daemon();
        match muyad::scheduler_host::spawn(state.clone(), muyad.clone()) {
            Ok(true) => eprintln!("muyad: owning the schedule timers"),
            Ok(false) => eprintln!("muyad: scheduler refused: another live owner holds the schedule lock (retrying in the background)"),
            Err(e) => eprintln!("muyad: scheduler not started: {e}"),
        }
        state
    } else {
        muya_core::schedules::ScheduleState::client()
    };

    // After an `Upgrade`: exit so launchd starts the new build (ptyd was told the same).
    muyad.set_on_upgrade(|| std::process::exit(0));

    // AC12: a permission prompt while no app is attached notifies (and auto-allows when the
    // setting is on). Off when HOME is unknown.
    if let Some(home) = std::env::var_os("HOME") {
        muyad.enable_prompt_watch(muyad::prompt_watch::PromptConfig::default_for(std::path::Path::new(&home)));
    }

    // P10: the bridge, shared by the Rpc methods and the broker's bridge_* agent tools.
    let bridge = muyad::bridge_host::MuyadBridgeHost::new(std::sync::Arc::downgrade(&muyad)).unwrap_or_else(|e| fail(format!("bridge: {e}")));
    bridge.start_pollers();
    // One password store for `vault.*` and for the broker's secret tools.
    let vault = std::sync::Arc::new(muya_core::credstore::CredStore::default());
    muyad.start_gateway(&vault);
    if let Some(gateway) = muyad.gateway() {
        gateway.repair_client_hooks();
    }
    let cyberark = std::sync::Arc::new(muya_core::cyberark::CyberarkState::default());
    let idle = muyad::vault_idle::IdleClock::new();
    muyad::vault_idle::spawn(vault.clone(), idle.clone(), muyad::vault_idle::configured_idle(), std::sync::Arc::downgrade(&muyad));
    let mut rpc = muyad::rpc::Rpc::new(schedules.clone()).with_muyad(std::sync::Arc::downgrade(&muyad)).with_bridge(bridge.clone()).with_vault(vault.clone()).with_cyberark(cyberark.clone()).with_idle(idle);
    // Notes vault sync: idle (no socket, no watcher, no vault access) until the operator switches it on.
    match muyad::sync_host::SyncHost::spawn(std::sync::Arc::downgrade(&muyad), bridge.clone()) {
        Ok(sync) => rpc = rpc.with_sync(sync),
        Err(e) => eprintln!("muyad: notes vault sync not started: {e}"),
    }
    // Custom model providers. The proxy's requests run on their own threads for the life of the daemon.
    let models = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap_or_else(|e| fail(format!("runtime: {e}")));
    let providers = muyad.state_dir().and_then(|dir| {
        use muya_core::background::{claude, model_proxy, providers};
        let proxy = model_proxy::ModelProxy::new(&dir, models.handle().clone()).map_err(|e| eprintln!("muyad: model providers not started: {e}")).ok()?;
        let weak = std::sync::Arc::downgrade(&muyad);
        Some(providers::Providers::open(providers::Config {
            state_dir: dir,
            audit_dir: muya_core::gateway::audit::audit_dir(),
            vault: vault.clone(),
            proxy,
            shell: Box::new(|| model_proxy::ShellProxy::from_env(muya_core::schedules::login_env())),
            login: Box::new(|| muya_core::schedules::login_env().iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
            claude: Box::new(claude::connection),
            changed: Box::new(move || {
                if let Some(m) = weak.upgrade() {
                    let _ = m.emit_event("background-config-changed", &serde_json::Value::Null);
                }
            }),
        }))
    });
    if let (Some(providers), Some(dir)) = (&providers, muyad.state_dir()) {
        let weak = std::sync::Arc::downgrade(&muyad);
        let tester = muya_core::background::provider_test::Tester::new(providers.clone(), &dir.join("pi"), move |event| {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event("background-config-test", &event);
            }
        });
        rpc = rpc.with_providers(providers.clone()).with_tester(tester);
    }
    // Agents without a terminal, for the app and for the MCP tools.
    // Off without a private state folder: their records could not be kept.
    let background = muyad.state_dir().map(|dir| {
        let weak = std::sync::Arc::downgrade(&muyad);
        let config = muya_core::background::manager::Config::standard(&dir).with_providers(providers.clone());
        muya_core::background::manager::Manager::open(config, move || {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event("background-changed", &serde_json::Value::Null);
            }
        })
    });
    if let (Some(b), Some(t)) = (&background, rpc.tester()) {
        b.set_tester(t);
    }
    let crews = background.as_ref().zip(muyad.state_dir()).map(|(b, dir)| {
        let weak = std::sync::Arc::downgrade(&muyad);
        muya_core::background::crew_run::Crews::open(muya_core::background::crew_run::Config::standard(&dir), b.clone(), move || {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event("background-crews-changed", &serde_json::Value::Null);
            }
        })
    });
    muyad.start_notices(background.clone(), crews.clone(), muyad::notice_host::Times::standard());
    if let (Some(b), Some(c), Some(dir)) = (&background, &crews, muyad.state_dir()) {
        let weak = std::sync::Arc::downgrade(&muyad);
        let pi = muya_core::background::pi_setup::PiHome::new(&dir.join("pi"));
        let pi = muya_core::background::pi_setup::PiSetup::new(pi, move || {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event("background-pi-changed", &serde_json::Value::Null);
            }
        });
        let old = pi.clone();
        std::thread::spawn(move || old.tidy());
        rpc = rpc.with_background(b.clone(), c.clone(), pi);
    }
    // A test-hooks build can make the two inventory methods unknown, to exercise the app's fallback.
    let no_inventory = cfg!(feature = "test-hooks") && std::env::var_os("MUYA_TEST_NO_INVENTORY").is_some();
    if !no_inventory {
        let weak = std::sync::Arc::downgrade(&muyad);
        let emit: muyad::inventory_host::Emit = std::sync::Arc::new(move |generation| {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event(muyad::inventory_host::EVENT, &serde_json::json!({ "generation": generation }));
            }
        });
        let prefs = std::env::var_os("HOME").map(|h| muyad::restore::prefs_path_in(std::path::Path::new(&h)));
        if let Some(host) = muyad::inventory_host::InventoryHost::production(muyad.state_dir(), prefs, emit) {
            rpc = rpc.with_inventory(host);
        }
    }
    if let Some(open) = open {
        rpc = rpc.with_extension(open(&muyad));
    }
    muyad.set_rpc(rpc);

    // D15 trigger: hands ptyd off to the sibling binary, or replaces it when idle; after the rpc handler exists.
    muyad.start_supervisor();

    // D15 trigger: hands ptyd off to the sibling binary, or replaces it when idle; after the rpc handler exists.
    muyad.start_supervisor();

    // Native beta self-update: only says "an update is available" (never installs by itself).
    muyad::switchover_host::spawn_poller(std::sync::Arc::downgrade(&muyad));

    // Opt-in during the transition: serve the MCP broker (muya_core::broker) from here. A live
    // broker socket (the Tauri app's) is left alone; muyad then runs without one.
    if args.iter().any(|a| a == "--broker") {
        match muyad::broker_host::MuyadBrokerHost::new(muyad.clone(), schedules).with_vault(vault).with_cyberark(cyberark).with_bridge(bridge).with_background(background, crews).spawn() {
            Ok(()) => eprintln!("muyad: serving the MCP broker"),
            Err(e) => eprintln!("muyad: broker not started: {e}"),
        }
    }

    if let Ok(meta) = std::fs::symlink_metadata(&socket) {
        if !meta.file_type().is_socket() {
            fail(format!("{} exists and is not a socket", socket.display()));
        }
        let _ = std::fs::remove_file(&socket);
    }
    let listener = UnixListener::bind(&socket)
        .unwrap_or_else(|e| fail(format!("bind {}: {e}", socket.display())));
    let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    // The app's release id (`com.staunch.muya`, also classic's) and the beta / bridge id are both accepted; the e2e build
    // (cargo feature `e2e`, never shipped) adds its throwaway ids.
    #[allow(unused_mut)]
    let mut accepted: Vec<String> = vec![muya_peer::APP_ID.into(), muya_peer::APP_NATIVE_ID.into(), muya_peer::MUYACTL_ID.into()];
    #[cfg(feature = "e2e")]
    {
        let ids = muya_switchover::v5::ids();
        // Only ids of the build's own namespace: an env override must not admit a production app.
        for id in [ids.release, ids.legacy] {
            if muya_switchover::in_e2e_namespace(&id) && !accepted.contains(&id) {
                accepted.push(id);
            }
        }
    }
    let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
    let operators: Vec<&str> = accepted.iter().copied().filter(|id| *id != muya_peer::MUYACTL_ID).collect();
    for stream in listener.incoming().flatten() {
        let sids = muyad.session_sids();
        match muya_peer::verify(&stream, &accepted, Some(&sids)) {
            Ok(peer) => {
                let caller = muyad::caller_for(&peer, &operators);
                let m = muyad.clone();
                std::thread::spawn(move || m.serve(stream, caller));
            }
            Err(why) => {
                let frame = muya_proto::Frame::Control(muya_proto::Control::Error {
                    code: muya_proto::ErrorCode::Refused,
                    message: why,
                    detail: None,
                });
                let mut s = stream;
                let _ = std::io::Write::write_all(&mut s, &frame.encode());
            }
        }
    }
}
