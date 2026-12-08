//! Cross-journal receipts use host-authored facts, never a replay of the proposal.
use super::CommitFact;
use crate::managed_ledger::Ledger;
use crate::managed_wire::{Hash, Receipt, RpcError};
use std::io;

/// The ledger permits only one dispatch in flight. Its base must therefore still be
/// the head, or the immediate parent of the one commit carrying its note.
pub(crate) fn evidence<'a>(commits: &'a [CommitFact], note: &str, base_commit: u64, base_ir: &Hash,
    candidate: &Hash, added: &[String]) -> io::Result<Option<&'a CommitFact>> {
    let conflict = || io::Error::new(io::ErrorKind::InvalidData, "host journal conflicts with the dispatch intent");
    let (head, prior) = commits.split_last().ok_or_else(conflict)?;
    if prior.iter().any(|c| c.note == note) { return Err(conflict()); }
    let found = head.note == note;
    let base = if found { prior.last().ok_or_else(conflict)? } else { head };
    if base.commit_id != base_commit || &base.candidate_ir_hash != base_ir { return Err(conflict()); }
    if !found { return Ok(None); }
    // Journal validation already proves that grants are sorted and that none were removed.
    let delta = head.grants.iter().filter(|g| base.grants.binary_search(g).is_err());
    if head.parent != Some(base_commit) || &head.candidate_ir_hash != candidate || !delta.eq(added) {
        return Err(conflict());
    }
    Ok(Some(head))
}

/// Called only after a new host has exclusively recovered the store and verified its head.
pub(super) fn reconcile(ledger: &mut Ledger, commits: &[CommitFact]) -> io::Result<()> {
    let Some(id) = ledger.dispatching()? else { return Ok(()) };
    let (base, base_ir, checked) = ledger.intent_facts(id)?;
    let found = evidence(commits, &format!("managed:{id}"), base, base_ir, &checked.ir_hash, &checked.added_caps)?;
    let receipt = match found {
        Some(c) => Receipt::Committed { proposal_id: id.clone(), commit_id: c.commit_id, generation: c.generation },
        None => Receipt::NotCommitted { proposal_id: id.clone(), error: RpcError::with_reason(
            "E_STORE_WRITE", "the recovered host journal has no commit for this proposal", "not_committed") },
    };
    ledger.finish(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicting_evidence_is_neither_a_commit_nor_a_proven_absence() {
        let ir: Hash = "a".repeat(64).parse().unwrap();
        let base = CommitFact { commit_id: 2, parent: None, candidate_ir_hash: ir.clone(),
            generation: 1, note: String::new(), grants: vec!["log".into()] };
        let note = "managed:repair";
        let added = vec!["clock".into()];
        let mut history = vec![base.clone(), CommitFact { commit_id: 5, parent: Some(2), generation: 2,
            note: note.into(), grants: vec!["clock".into(), "log".into()], ..base }];
        let check = |h: &[CommitFact]| evidence(h, note, 2, &ir, &ir, &added).map(|c| c.map(|c| c.commit_id));
        assert_eq!(check(&history[..1]).unwrap(), None);
        assert_eq!(check(&history).unwrap(), Some(5));
        history[1].note = "managed:other".into();
        assert!(check(&history).is_err(), "another same-IR commit is not proof of absence");
        history[1].note = note.into();
        history[1].grants = vec!["log".into()];
        assert!(check(&history).is_err(), "approval did not install its exact grant");
        history[1].grants.insert(0, "clock".into());
        history[1].candidate_ir_hash = "b".repeat(64).parse().unwrap();
        assert!(check(&history).is_err(), "note alone authenticated the wrong candidate");
        history[1].candidate_ir_hash = ir.clone();
        history[0].note = note.into();
        assert!(check(&history).is_err(), "ambiguous duplicate receipt");
    }
}
