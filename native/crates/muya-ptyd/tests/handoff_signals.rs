//! AC8 (h): with an asynchronous signal handler installed the quiesce step fails its assertion (AS1). Its own test
//! binary: installing a handler would break the handoff tests running in parallel in the same process.

mod common;

use common::*;
use muya_proto::{Control, HandoffRefusal};

extern "C" fn on_usr2(_: libc::c_int) {}

#[test]
fn handoff_quiesce_refuses_when_an_async_signal_handler_is_installed() {
    let p = InProc::new("sig");
    p.d.set_handoff_hooks(muya_ptyd::HandoffHooks { exec_path: Some("/nonexistent/muya-ptyd".into()), ..Default::default() });
    let mut c = p.client();
    let (a, _) = c.spawn("exec cat", None);
    // Control: without a handler the handoff gets past the quiesce step (and fails later, at the exec call).
    assert!(muya_ptyd::handoff::async_signal_handlers().is_empty(), "{:?}", muya_ptyd::handoff::async_signal_handlers());
    c.send(muya_proto::Frame::Control(Control::Handoff { exe: BIN.into(), cdhash: None }));
    assert!(matches!(c.control(), Control::HandoffStarting { .. }));
    assert!(matches!(c.control(), Control::HandoffRefused { reason: HandoffRefusal::ExecFailed, .. }));
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_usr2 as extern "C" fn(libc::c_int) as usize;
        assert_eq!(libc::sigaction(libc::SIGUSR2, &sa, std::ptr::null_mut()), 0);
    }
    assert_eq!(muya_ptyd::handoff::async_signal_handlers(), vec![libc::SIGUSR2]);
    match c.request(Control::Handoff { exe: BIN.into(), cdhash: None }) {
        Control::HandoffRefused { reason: HandoffRefusal::Busy, detail } => assert!(detail.contains("signal handlers"), "{detail}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(c.list().len(), 1);
    assert_typeable(&mut c, a, "after-signal-refusal");
    unsafe { libc::signal(libc::SIGUSR2, libc::SIG_DFL) };
}
