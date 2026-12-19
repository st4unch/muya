//! Which device of the group is active (PRD §6.3): an epoch counter, ties broken by the lower public key.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupState {
    pub epoch: u64,
    /// Public key (hex) of the active device; empty means nobody has claimed yet.
    pub active: String,
    /// Another device acknowledged this device's claim.
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimReply {
    Accepted,
    Newer { epoch: u64, active: String },
}

impl GroupState {
    /// A missing or unreadable file is "nobody has claimed yet": the next claim settles it.
    pub fn load(dir: &Path) -> GroupState {
        std::fs::read(dir.join("group.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("group.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, dir.join("group.json"))
    }
}

/// A claim for (`epoch`, `from`) beats the state when it is a later epoch, or the same epoch from the lower key.
fn beats(epoch: u64, from: &str, cur_epoch: u64, cur_active: &str) -> bool {
    epoch > cur_epoch || (epoch == cur_epoch && (cur_active.is_empty() || from <= cur_active))
}

/// No honest group jumps this far in one step; a bigger claimed epoch is an attempt to lock the group.
pub const MAX_EPOCH_JUMP: u64 = 1024;

pub fn begin_claim(s: &GroupState, _me: &str) -> u64 {
    s.epoch.saturating_add(1)
}

pub fn on_claim(s: &mut GroupState, from: &str, epoch: u64, _me: &str) -> ClaimReply {
    if epoch <= s.epoch.saturating_add(MAX_EPOCH_JUMP) && beats(epoch, from, s.epoch, &s.active) {
        s.epoch = epoch;
        s.active = from.to_string();
        s.confirmed = false;
        ClaimReply::Accepted
    } else {
        ClaimReply::Newer { epoch: s.epoch, active: s.active.clone() }
    }
}

/// Settles our own claim. The state may have moved while we waited for replies (the peer's simultaneous claim),
/// so our claim competes by the same rule as any other and never overrides a better one.
/// A `Newer` reply is believed only if it names a group member (or us) and stays within `MAX_EPOCH_JUMP`;
/// any other counts as an unreachable peer.
pub fn finish_claim(s: &mut GroupState, me: &str, epoch: u64, replies: &[ClaimReply], reachable: usize, members: &[String]) {
    let mut best = (s.epoch, s.active.clone());
    let mut all_accepted = true;
    let mut ignored = 0usize;
    for r in replies {
        if let ClaimReply::Newer { epoch: e, active: a } = r {
            if *e > s.epoch.saturating_add(MAX_EPOCH_JUMP) || !(a == me || members.iter().any(|m| m == a)) {
                ignored += 1;
                continue;
            }
            all_accepted = false;
            if beats(*e, a, best.0, &best.1) {
                best = (*e, a.clone());
            }
        }
    }
    if all_accepted && beats(epoch, me, best.0, &best.1) {
        best = (epoch, me.to_string());
    }
    s.confirmed = all_accepted && reachable.saturating_sub(ignored) > 0 && best.1 == me;
    (s.epoch, s.active) = best;
}

pub fn is_active(s: &GroupState, me: &str) -> bool {
    s.active == me
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aa";
    const B: &str = "bb";
    const C: &str = "cc";

    fn members() -> Vec<String> {
        vec![A.into(), B.into(), C.into()]
    }

    fn st(epoch: u64, active: &str) -> GroupState {
        GroupState { epoch, active: active.into(), confirmed: false }
    }

    #[test]
    fn claim_accepted_moves_active() {
        let mut s = st(3, B);
        assert_eq!(begin_claim(&s, A), 4);
        assert_eq!(on_claim(&mut s, A, 4, B), ClaimReply::Accepted);
        assert_eq!((s.epoch, s.active.as_str()), (4, A));
        assert!(!is_active(&s, B) && is_active(&s, A));
        let mut nobody = GroupState::default();
        assert_eq!(on_claim(&mut nobody, C, 0, A), ClaimReply::Accepted, "an empty group accepts any claim");
        assert_eq!(nobody.active, C);
    }

    #[test]
    fn stale_claim_is_answered_with_newer() {
        let mut s = st(5, B);
        assert_eq!(on_claim(&mut s, A, 4, B), ClaimReply::Newer { epoch: 5, active: B.into() });
        assert_eq!(on_claim(&mut s, C, 5, B), ClaimReply::Newer { epoch: 5, active: B.into() }, "same epoch: the higher key loses");
        assert_eq!(s, st(5, B), "a refused claim changes nothing");
    }

    #[test]
    fn simultaneous_claims_converge() {
        // Review Focus 3: both sides claim epoch 5 at the same moment, in every order the messages can cross.
        for a_first in [true, false] {
            let (mut a, mut b) = (st(4, C), st(4, C));
            let (ea, eb) = (begin_claim(&a, A), begin_claim(&b, B));
            assert_eq!((ea, eb), (5, 5));
            let (ra, rb);
            if a_first {
                rb = on_claim(&mut b, A, ea, B);
                ra = on_claim(&mut a, B, eb, A);
            } else {
                ra = on_claim(&mut a, B, eb, A);
                rb = on_claim(&mut b, A, ea, B);
            }
            finish_claim(&mut a, A, ea, &[rb], 1, &members());
            finish_claim(&mut b, B, eb, &[ra], 1, &members());
            assert_eq!((a.epoch, &a.active), (b.epoch, &b.active), "a_first={a_first}");
            assert_eq!(a.active, A, "the lower key wins the tie");
        }
        // One side already finished (holds epoch 5) when the other side's claim for 5 arrives.
        let (mut a, mut b) = (st(5, A), st(5, B));
        assert_eq!(on_claim(&mut b, A, 5, B), ClaimReply::Accepted, "lower key takes over a finished claim of the same epoch");
        assert_eq!(on_claim(&mut a, B, 5, A), ClaimReply::Newer { epoch: 5, active: A.into() });
        finish_claim(&mut a, A, 5, &[ClaimReply::Accepted], 1, &members());
        finish_claim(&mut b, B, 5, &[ClaimReply::Newer { epoch: 5, active: A.into() }], 1, &members());
        assert_eq!(a, GroupState { epoch: 5, active: A.into(), confirmed: true });
        assert_eq!((b.epoch, b.active.as_str(), b.confirmed), (5, A, false));
    }

    #[test]
    fn newer_reply_is_adopted() {
        let mut s = st(4, C);
        finish_claim(&mut s, A, 5, &[ClaimReply::Accepted, ClaimReply::Newer { epoch: 9, active: B.into() }], 2, &members());
        assert_eq!((s.epoch, s.active.as_str(), s.confirmed), (9, B, false));
        // A Newer reply older than what is already known never moves the state back.
        let mut s = st(9, B);
        finish_claim(&mut s, A, 5, &[ClaimReply::Newer { epoch: 7, active: C.into() }], 1, &members());
        assert_eq!((s.epoch, s.active.as_str()), (9, B));
    }

    #[test]
    fn unreachable_peers_give_unconfirmed() {
        let mut s = st(2, B);
        finish_claim(&mut s, A, 3, &[], 0, &members());
        assert_eq!(s, GroupState { epoch: 3, active: A.into(), confirmed: false });
        assert!(is_active(&s, A));
        let mut s = st(2, B);
        finish_claim(&mut s, A, 3, &[ClaimReply::Accepted], 1, &members());
        assert!(s.confirmed);
    }

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(GroupState::load(dir.path()), GroupState::default());
        let s = GroupState { epoch: 12, active: A.into(), confirmed: true };
        s.save(dir.path()).unwrap();
        assert_eq!(GroupState::load(dir.path()), s);
        assert!(!dir.path().join("group.json.tmp").exists());
        std::fs::write(dir.path().join("group.json"), b"garbage").unwrap();
        assert_eq!(GroupState::load(dir.path()), GroupState::default());
    }

    #[test]
    fn huge_epoch_claim_is_refused_and_state_unchanged() {
        for epoch in [u64::MAX, 5 + MAX_EPOCH_JUMP + 1] {
            let mut s = st(5, B);
            assert_eq!(on_claim(&mut s, A, epoch, B), ClaimReply::Newer { epoch: 5, active: B.into() }, "{epoch}");
            assert_eq!(s, st(5, B));
        }
        let mut s = st(5, B);
        assert_eq!(on_claim(&mut s, A, 5 + MAX_EPOCH_JUMP, B), ClaimReply::Accepted, "the edge of the allowed jump");
        let mut near_max = st(u64::MAX - 2, B);
        assert_eq!(on_claim(&mut near_max, A, u64::MAX, B), ClaimReply::Accepted, "saturating, no overflow");
    }

    #[test]
    fn newer_with_unknown_active_is_ignored() {
        let mut s = st(4, C);
        let stranger = ClaimReply::Newer { epoch: 6, active: "not-a-member".into() };
        finish_claim(&mut s, A, 5, &[stranger], 1, &members());
        assert_eq!((s.epoch, s.active.as_str(), s.confirmed), (5, A, false), "the bogus reply counts as unreachable: our claim stands, unconfirmed");
        let mut s = st(4, C);
        finish_claim(&mut s, A, 5, &[ClaimReply::Newer { epoch: 6, active: A.into() }], 1, &members());
        assert_eq!((s.epoch, s.active.as_str()), (6, A), "a reply naming us is allowed");
    }

    #[test]
    fn newer_with_huge_epoch_is_ignored() {
        let mut s = st(4, C);
        let huge = ClaimReply::Newer { epoch: u64::MAX, active: B.into() };
        finish_claim(&mut s, A, 5, &[huge], 1, &members());
        assert_eq!((s.epoch, s.active.as_str(), s.confirmed), (5, A, false), "never adopted; counts as unreachable");
        let mut s = st(4, C);
        let edge = ClaimReply::Newer { epoch: 4 + MAX_EPOCH_JUMP, active: B.into() };
        finish_claim(&mut s, A, 5, &[edge], 1, &members());
        assert_eq!((s.epoch, s.active.as_str()), (4 + MAX_EPOCH_JUMP, B));
    }

    #[test]
    fn begin_claim_saturates() {
        assert_eq!(begin_claim(&st(u64::MAX, B), A), u64::MAX);
        assert_eq!(begin_claim(&st(7, B), A), 8);
    }
}
