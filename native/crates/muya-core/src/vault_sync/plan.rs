//! Compare local, remote and base per path (PRD §6.2 Plan). Pull-only: no action ever changes the remote.

use super::manifest::Manifest;
use super::path::RelPath;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    TakeRemote(RelPath),
    DeleteLocal(RelPath),
    Resolve(RelPath),
    KeepLocal(RelPath),
    AdoptBase(RelPath),
    CollisionSkip(RelPath),
}

impl Action {
    pub(crate) fn path(&self) -> &RelPath {
        match self {
            Action::TakeRemote(p)
            | Action::DeleteLocal(p)
            | Action::Resolve(p)
            | Action::KeepLocal(p)
            | Action::AdoptBase(p)
            | Action::CollisionSkip(p) => p,
        }
    }
}

pub fn plan(local: &Manifest, remote: &Manifest, base: &Manifest, is_resolver: bool) -> Vec<Action> {
    let mut local_keys: BTreeMap<String, BTreeSet<&RelPath>> = BTreeMap::new();
    for p in local.entries.keys() {
        local_keys.entry(p.fold_key()).or_default().insert(p);
    }
    let all: BTreeSet<&RelPath> = local
        .entries
        .keys()
        .chain(remote.entries.keys())
        .chain(base.entries.keys())
        .chain(local.unsynced.iter())
        .chain(remote.unsynced.iter())
        .collect();

    let mut out = Vec::new();
    for p in all {
        let (l, r, b) = (local.entries.get(p), remote.entries.get(p), base.entries.get(p));
        if local.unsynced.contains(p) || remote.unsynced.contains(p) {
            out.push(Action::KeepLocal(p.clone()));
            continue;
        }
        if r.is_some() && local_keys.get(&p.fold_key()).is_some_and(|set| set.iter().any(|q| *q != p)) {
            out.push(Action::CollisionSkip(p.clone()));
            continue;
        }
        let p = p.clone();
        let action = match (l, r) {
            (Some(l), Some(r)) if l.hash == r.hash => {
                if b.is_some_and(|b| b.hash == l.hash) {
                    continue;
                }
                Action::AdoptBase(p)
            }
            (Some(l), Some(r)) => {
                let l_changed = b.is_none_or(|b| b.hash != l.hash);
                let r_changed = b.is_none_or(|b| b.hash != r.hash);
                if !l_changed {
                    Action::TakeRemote(p)
                } else if !r_changed || l.supersedes.contains(&r.hash) {
                    Action::KeepLocal(p)
                } else if r.supersedes.contains(&l.hash) {
                    Action::TakeRemote(p)
                } else if is_resolver {
                    Action::Resolve(p)
                } else {
                    Action::KeepLocal(p)
                }
            }
            (Some(l), None) => match b {
                Some(b) if b.hash == l.hash => Action::DeleteLocal(p),
                _ => Action::KeepLocal(p),
            },
            (None, Some(r)) => match b {
                Some(b) if b.hash == r.hash => Action::KeepLocal(p),
                _ => Action::TakeRemote(p),
            },
            (None, None) => Action::AdoptBase(p),
        };
        out.push(action);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_sync::manifest::Entry;

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    fn e(hash: &str) -> Entry {
        Entry { hash: hash.into(), size: 1, mtime_ms: 0, supersedes: vec![] }
    }

    fn es(hash: &str, sup: &[&str]) -> Entry {
        Entry { supersedes: sup.iter().map(|s| s.to_string()).collect(), ..e(hash) }
    }

    fn m(items: &[(&str, Entry)]) -> Manifest {
        Manifest { entries: items.iter().map(|(p, e)| (rp(p), e.clone())).collect(), ..Manifest::default() }
    }

    fn one(local: &[(&str, Entry)], remote: &[(&str, Entry)], base: &[(&str, Entry)], resolver: bool) -> Vec<Action> {
        plan(&m(local), &m(remote), &m(base), resolver)
    }

    #[test]
    fn row_1_remote_changed_takes_remote() {
        assert_eq!(one(&[("a", e("1"))], &[("a", e("2"))], &[("a", e("1"))], false), [Action::TakeRemote(rp("a"))]);
        assert_eq!(one(&[], &[("a", e("2"))], &[], false), [Action::TakeRemote(rp("a"))]);
    }

    #[test]
    fn row_2_local_changed_keeps_local() {
        assert_eq!(one(&[("a", e("2"))], &[("a", e("1"))], &[("a", e("1"))], true), [Action::KeepLocal(rp("a"))]);
        assert_eq!(one(&[("a", e("2"))], &[], &[], true), [Action::KeepLocal(rp("a"))]);
    }

    #[test]
    fn row_3_remote_deleted_deletes_local() {
        assert_eq!(one(&[("a", e("1"))], &[], &[("a", e("1"))], false), [Action::DeleteLocal(rp("a"))]);
    }

    #[test]
    fn row_4_local_deleted_keeps_local_state() {
        assert_eq!(one(&[], &[("a", e("1"))], &[("a", e("1"))], true), [Action::KeepLocal(rp("a"))]);
    }

    #[test]
    fn row_5_equal_hash_adopts_base() {
        assert_eq!(one(&[("a", e("2"))], &[("a", e("2"))], &[("a", e("1"))], false), [Action::AdoptBase(rp("a"))]);
        assert_eq!(one(&[("a", e("2"))], &[("a", e("2"))], &[], false), [Action::AdoptBase(rp("a"))]);
        assert!(one(&[("a", e("2"))], &[("a", e("2"))], &[("a", e("2"))], false).is_empty());
    }

    #[test]
    fn row_6_superseded_local_takes_remote() {
        let r = es("3", &["2"]);
        assert_eq!(one(&[("a", e("2"))], &[("a", r)], &[("a", e("1"))], true), [Action::TakeRemote(rp("a"))]);
    }

    #[test]
    fn row_7_both_changed_resolver_resolves_other_keeps() {
        let args = (&[("a", e("2"))][..], &[("a", e("3"))][..], &[("a", e("1"))][..]);
        assert_eq!(one(args.0, args.1, args.2, true), [Action::Resolve(rp("a"))]);
        assert_eq!(one(args.0, args.1, args.2, false), [Action::KeepLocal(rp("a"))]);
        assert_eq!(one(&[("a", e("2"))], &[("a", e("3"))], &[], true), [Action::Resolve(rp("a"))]);
    }

    #[test]
    fn row_7b_already_absorbed_remote_is_not_resolved_again() {
        let l = es("2", &["3"]);
        assert_eq!(one(&[("a", l)], &[("a", e("3"))], &[("a", e("1"))], true), [Action::KeepLocal(rp("a"))]);
    }

    #[test]
    fn row_8_edit_beats_delete_remote_edit() {
        assert_eq!(one(&[], &[("a", e("2"))], &[("a", e("1"))], true), [Action::TakeRemote(rp("a"))]);
    }

    #[test]
    fn row_9_edit_beats_delete_local_edit() {
        assert_eq!(one(&[("a", e("2"))], &[], &[("a", e("1"))], true), [Action::KeepLocal(rp("a"))]);
    }

    #[test]
    fn row_10_both_deleted_drops_base() {
        assert_eq!(one(&[], &[], &[("a", e("1"))], false), [Action::AdoptBase(rp("a"))]);
    }

    #[test]
    fn row_11_fold_key_collision_is_skipped() {
        assert_eq!(
            one(&[("note.md", e("1"))], &[("Note.md", e("2"))], &[], false),
            [Action::CollisionSkip(rp("Note.md")), Action::KeepLocal(rp("note.md"))]
        );
    }

    #[test]
    fn unsynced_remote_never_deletes() {
        let mut remote = m(&[]);
        remote.unsynced.insert(rp("a"));
        let local = m(&[("a", e("1"))]);
        let base = m(&[("a", e("1"))]);
        for resolver in [true, false] {
            assert_eq!(plan(&local, &remote, &base, resolver), [Action::KeepLocal(rp("a"))]);
        }
        let mut local2 = m(&[("b", e("2"))]);
        local2.unsynced.insert(rp("a"));
        let remote2 = m(&[("a", e("9")), ("b", e("2"))]);
        assert_eq!(plan(&local2, &remote2, &m(&[("a", e("1"))]), true), [Action::KeepLocal(rp("a")), Action::AdoptBase(rp("b"))]);
    }

    #[test]
    fn empty_base_two_full_vaults_never_deletes() {
        let local = [("a", e("1")), ("b", e("2")), ("c", e("3"))];
        let remote = [("a", e("1")), ("b", e("9")), ("d", e("4"))];
        for resolver in [true, false] {
            let acts = one(&local, &remote, &[], resolver);
            assert!(!acts.iter().any(|a| matches!(a, Action::DeleteLocal(_))), "{acts:?}");
            assert!(one(&local, &[], &[], resolver).iter().all(|a| matches!(a, Action::KeepLocal(_))));
        }
    }
}
