//! Transport-independent notes-vault sync engine (PRD vault-sync §6.1-6.2).

pub mod apply;
pub mod config;
pub mod engine;
pub mod group;
pub mod manifest;
pub mod merge;
pub mod path;
pub mod plan;
pub mod scan;
pub mod serve;
pub mod transport;
pub mod versions;
pub mod watch;
pub mod wire;

pub use apply::{delete_file, write_file, ApplyError};
pub use engine::{local_manifest, sync_round, Report, SyncError, SyncState};
pub use manifest::{Entry, Manifest};
pub use merge::{conflict_name, merge_md, MergeOutcome};
pub use path::{is_excluded, resolve_in, PathError, RelPath};
pub use plan::{plan, Action};
pub use scan::{scan, Limits, ScanError, ScanResult, SkipReason};
pub use transport::{SyncTransport, TransportError};
pub use versions::Versions;
