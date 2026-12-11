//! `folder_access.probe` (PRD folder-access): macOS consent for Documents, Desktop and Downloads, asked from inside
//! the process that needs it. The `ptyd` leg goes through the ptyd frame pair (the result is an unsolicited frame with
//! its own arm in `read_ptyd`, never a reply); the `muyad` leg lists the folder here, on a thread of its own.

use crate::Muyad;
use muya_peer::folder_probe::{FolderProbes, PROBE_DEADLINE, ProbeFn};
use muya_proto::{Control, MINOR_FOLDER_ACCESS, PROBE_FOLDERS, PROTO_MAJOR};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// This daemon's own identity, taken by build.rs from the plist it embeds (an e2e build reports its renamed id).
pub const BUNDLE_ID: &str = env!("MUYA_DAEMON_BUNDLE_ID");

/// What muyad probes with unless a test injects another (D10): a test or e2e build never touches the real folders,
/// whatever `HOME` it inherits; a release build uses the passwd-home gate.
pub fn default_prober() -> ProbeFn {
    default_prober_with(Arc::new(muya_peer::folder_probe::list_dir))
}

#[doc(hidden)]
#[cfg(any(test, feature = "test-hooks", feature = "e2e"))]
pub fn default_prober_with(_list: muya_peer::folder_probe::Lister) -> ProbeFn {
    muya_peer::folder_probe::inert_prober()
}

#[doc(hidden)]
#[cfg(not(any(test, feature = "test-hooks", feature = "e2e")))]
pub fn default_prober_with(list: muya_peer::folder_probe::Lister) -> ProbeFn {
    muya_peer::folder_probe::make_prober(muya_peer::folder_probe::real_install, muya_peer::passwd_home, list)
}

/// `(status, bundle_id)` of a result frame.
type Answer = (String, String);

pub struct FolderAccess {
    own: Mutex<Arc<FolderProbes>>,
    /// RPC calls waiting for ptyd's result frame, by folder.
    waiters: Mutex<HashMap<String, Vec<(u64, Sender<Answer>)>>>,
    next: AtomicU64,
}

impl Default for FolderAccess {
    fn default() -> Self {
        Self { own: Mutex::new(Arc::new(FolderProbes::new(default_prober(), PROBE_DEADLINE))), waiters: Mutex::default(), next: AtomicU64::new(1) }
    }
}

impl FolderAccess {
    /// ptyd's result frame: every call waiting for that folder gets it. A frame nobody waits for is dropped.
    pub(crate) fn deliver(&self, folder: &str, status: String, bundle_id: String) {
        let waiting = self.waiters.lock().unwrap().remove(folder).unwrap_or_default();
        for (_, tx) in waiting {
            let _ = tx.send((status.clone(), bundle_id.clone()));
        }
    }

    /// The link to ptyd ended: waiting calls see a closed channel and fail instead of hanging.
    pub(crate) fn link_lost(&self) {
        self.waiters.lock().unwrap().clear();
    }
}

impl Muyad {
    /// Replaces the folder prober of the `muyad` leg and its deadline (tests).
    pub fn set_folder_prober(&self, prober: ProbeFn, deadline: Duration) {
        *self.folder_access.own.lock().unwrap() = Arc::new(FolderProbes::new(prober, deadline));
    }

    /// `folder_access.probe({folder, process})` -> `{process, status, bundle_id}`.
    pub(crate) fn folder_access_probe(self: &Arc<Self>, params: &str, cancel: &AtomicBool) -> Result<Value, String> {
        let p: Value = serde_json::from_str(params).map_err(|e| format!("BadRequest: {e}"))?;
        let folder = p.get("folder").and_then(Value::as_str).unwrap_or("");
        if !PROBE_FOLDERS.contains(&folder) {
            return Err("BadRequest: folder must be documents, desktop or downloads".into());
        }
        match p.get("process").and_then(Value::as_str).unwrap_or("") {
            "muyad" => {
                let own = self.folder_access.own.lock().unwrap().clone();
                Ok(json!({ "process": "muyad", "status": own.probe(folder).as_str(), "bundle_id": BUNDLE_ID }))
            }
            "ptyd" => self.folder_probe_ptyd(folder, cancel),
            _ => Err("BadRequest: process must be ptyd or muyad".into()),
        }
    }

    fn folder_probe_ptyd(self: &Arc<Self>, folder: &str, cancel: &AtomicBool) -> Result<Value, String> {
        self.ensure_link().map_err(|e| e.to_string())?;
        // Checked on ptyd's Welcome: an older ptyd would answer the unknown frame with an error, and a link in
        // compatibility mode (another major) carries no new messages at all.
        let new_enough = self.ptyd_incompat.lock().unwrap().is_none()
            && self.ptyd_version.lock().unwrap().as_ref().is_some_and(|v| v.major == PROTO_MAJOR && v.minor >= MINOR_FOLDER_ACCESS);
        if !new_enough {
            return Ok(json!({ "process": "ptyd", "status": "unavailable", "bundle_id": "" }));
        }
        // Registered before the request: the result frame may follow the `Ok` immediately.
        let (tx, rx) = channel();
        let id = self.folder_access.next.fetch_add(1, Ordering::Relaxed);
        self.folder_access.waiters.lock().unwrap().entry(folder.to_owned()).or_default().push((id, tx));
        let forget = || {
            if let Some(v) = self.folder_access.waiters.lock().unwrap().get_mut(folder) {
                v.retain(|(i, _)| *i != id);
            }
        };
        match self.request(Control::FolderProbe { folder: folder.to_owned() }) {
            Ok(Control::Ok) => {}
            Ok(Control::Error { message, .. }) => {
                forget();
                return Err(format!("BadRequest: ptyd refused the folder probe: {message}"));
            }
            Ok(other) => {
                forget();
                return Err(format!("ptyd answered the folder probe with {other:?}"));
            }
            Err(e) => {
                forget();
                return Err(e.to_string());
            }
        }
        // ptyd ends every probe itself (120 s deadline, handoff); the cap here only guards a ptyd that went silent.
        let end = Instant::now() + PROBE_DEADLINE + Duration::from_secs(30);
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok((status, bundle_id)) => return Ok(json!({ "process": "ptyd", "status": status, "bundle_id": bundle_id })),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("the link to ptyd ended during the folder probe".into()),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::Relaxed) || Instant::now() >= end {
                        forget();
                        return Err("the folder probe was cancelled or ptyd did not answer".into());
                    }
                }
            }
        }
    }
}
