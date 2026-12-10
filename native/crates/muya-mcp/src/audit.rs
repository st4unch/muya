//! The audit sender (PRD docs/prd-mcp-gateway.md §5.4, §7.2): after a meta-tool reply has been written, one
//! `gw.record` line goes to the broker. The queue holds 64 records and drops the rest; one detached thread, started
//! on the first record, connects, writes one line, reads one line with a 1 s timeout each way and ignores the
//! answer. Nothing here can delay or change a reply, and nothing is waited for at exit: the main loop returns at
//! stdin EOF and the process ends with records still queued, by design.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;

pub const QUEUE: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(1);

/// `clientInfo.name` from `initialize`, reduced to what the audit records: a claim, not verified.
static CLIENT: Mutex<String> = Mutex::new(String::new());

pub fn note_client(initialize_params: &Value) {
    let name = initialize_params["clientInfo"]["name"].as_str().unwrap_or("").to_lowercase();
    let kind = if name.contains("claude") {
        "claude"
    } else if name.contains("codex") {
        "codex"
    } else {
        "unknown"
    };
    if let Ok(mut c) = CLIENT.lock() {
        *c = kind.to_string();
    }
}

pub fn client() -> String {
    CLIENT.lock().ok().map(|c| c.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "unknown".into())
}

fn sender() -> Option<&'static SyncSender<Value>> {
    static TX: OnceLock<Option<SyncSender<Value>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<Value>(QUEUE);
        std::thread::Builder::new().name("muya-audit".into()).spawn(move || drain(rx)).ok().map(|_| tx)
    })
    .as_ref()
}

/// Offer a record; a full queue, or a thread that could not start, drops it.
pub fn offer(record: Value) {
    if let Some(tx) = sender() {
        let _ = tx.try_send(record);
    }
}

fn drain(rx: Receiver<Value>) {
    for record in rx {
        send_one(&record);
    }
}

fn send_one(record: &Value) {
    let Ok(mut stream) = UnixStream::connect(super::app_socket_path()) else { return };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(mut line) = serde_json::to_string(record) else { return };
    line.push('\n');
    if stream.write_all(line.as_bytes()).is_err() {
        return;
    }
    let mut answer = String::new();
    let _ = BufReader::new(stream).read_line(&mut answer);
}
