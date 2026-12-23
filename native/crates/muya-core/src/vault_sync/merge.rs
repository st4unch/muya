//! Three-way Markdown merge and conflict-copy names (PRD D7, D8).

use super::path::RelPath;
use chrono::{DateTime, Utc};

#[derive(Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    Clean(String),
    Conflict,
}

/// Any conflict region means `Conflict`; the marker text is never kept.
pub fn merge_md(base: &str, local: &str, remote: &str) -> MergeOutcome {
    match diffy::merge(base, local, remote) {
        Ok(text) => MergeOutcome::Clean(text),
        Err(_) => MergeOutcome::Conflict,
    }
}

/// `dir/<stem> (conflict <device> <YYYYMMDD-HHMM>).<ext>`
pub fn conflict_name(path: &RelPath, device: &str, at: DateTime<Utc>) -> RelPath {
    let device: String = device
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-' { c } else { '_' })
        .take(32)
        .collect();
    let (dir, file) = match path.as_str().rsplit_once('/') {
        Some((d, f)) => (format!("{d}/"), f),
        None => (String::new(), path.as_str()),
    };
    let (stem, ext) = match file.rfind('.') {
        Some(i) if i > 0 => (&file[..i], &file[i..]),
        _ => (file, ""),
    };
    let name = format!("{dir}{stem} (conflict {device} {}){ext}", at.format("%Y%m%d-%H%M"));
    RelPath::parse(&name).expect("components of a valid path plus a sanitised suffix stay valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 19, 9, 5, 59).unwrap()
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn non_overlapping_edits_merge_clean() {
        let base = lines(12);
        let local = base.replace("line 2\n", "local edit\n");
        let remote = base.replace("line 11\n", "remote edit\n");
        let MergeOutcome::Clean(out) = merge_md(&base, &local, &remote) else { panic!("expected clean") };
        assert!(out.contains("local edit") && out.contains("remote edit"));
        assert!(!out.contains("<<<<<<<"));
    }

    #[test]
    fn overlapping_edits_conflict() {
        let base = lines(5);
        let local = base.replace("line 3\n", "mine\n");
        let remote = base.replace("line 3\n", "theirs\n");
        assert_eq!(merge_md(&base, &local, &remote), MergeOutcome::Conflict);
    }

    #[test]
    fn identical_edits_clean() {
        let base = lines(5);
        let both = base.replace("line 3\n", "same\n");
        assert_eq!(merge_md(&base, &both, &both), MergeOutcome::Clean(both));
    }

    #[test]
    fn conflict_name_keeps_extension_and_dir() {
        let p = RelPath::parse("notes/deep/a.note.md").unwrap();
        assert_eq!(conflict_name(&p, "MacBook Air", at()).as_str(), "notes/deep/a.note (conflict MacBook Air 20261219-0905).md");
    }

    #[test]
    fn conflict_name_sanitises_device() {
        let p = RelPath::parse("a.md").unwrap();
        let n = conflict_name(&p, "a/../b", at());
        assert!(!n.as_str().contains('/') && !n.as_str().contains(".."), "{n}");
        let long = conflict_name(&p, &"x".repeat(100), at());
        assert_eq!(long.as_str().matches('x').count(), 32);
    }

    #[test]
    fn conflict_name_no_extension() {
        let p = RelPath::parse("dir/README").unwrap();
        assert_eq!(conflict_name(&p, "m", at()).as_str(), "dir/README (conflict m 20261219-0905)");
    }
}
