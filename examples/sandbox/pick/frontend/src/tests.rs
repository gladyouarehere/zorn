use super::*;
use std::os::unix::fs::FileExt;

fn setup() -> (Capture, OwnedFd, Base) {
    let fd = unsafe { libc::memfd_create(c"test-capture".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mailbox = unsafe { File::from_raw_fd(fd) };
    mailbox.set_len(SIZE as u64).unwrap();
    let (view, peer) = RawFrameView::channel().unwrap();
    let base = Base { target: "host".into(), generation: 1, ir_hash: "a".repeat(64), commit_id: None };
    (Capture { mailbox, view, attested: Some(base.clone()), last_sequence: 0,
        submissions: VecDeque::new(), presentations: VecDeque::new(), bytes: 0 }, peer, base)
}

fn slot(c: &Capture, base: &Base, sequence: u64, ids: &[u32]) {
    let objects = (1..=9).map(|id| format!(r#"{{"id":{id},"mesh":"Box","material":"Car","override":null}}"#)).collect::<Vec<_>>().join(",");
    let json = format!(r#"{{"names":["sky","a","b","c","d","e","f","g","h","sun"],"objects":[{objects}],"materials":{{"car":{{"r":1, "g":2}}}},"models":[]}}"#);
    let mut h = [0u8; HEADER];
    h[..8].copy_from_slice(b"ZRCAP001");
    h[8..12].copy_from_slice(&2u32.to_le_bytes());
    h[12..16].copy_from_slice(&(ids.len() as u32).to_le_bytes());
    h[16..20].copy_from_slice(&1u32.to_le_bytes());
    h[20..24].copy_from_slice(&(json.len() as u32).to_le_bytes());
    h[24..32].copy_from_slice(&sequence.to_le_bytes());
    h[32..40].copy_from_slice(&base.generation.to_le_bytes());
    h[40..104].copy_from_slice(base.ir_hash.as_bytes());
    c.mailbox.write_all_at(json.as_bytes(), HEADER as u64).unwrap();
    let mut planes = vec![255; ids.len() * 4];
    for id in ids { planes.extend_from_slice(&id.to_le_bytes()); }
    c.mailbox.write_all_at(&planes, (HEADER + META) as u64).unwrap();
    c.mailbox.write_all_at(&h, 0).unwrap();
}

#[test]
fn exact_slot_is_immutable_and_requires_attestation_and_confirmation() {
    let (mut c, _peer, base) = setup();
    slot(&c, &base, 1, &[0, 7]);
    assert!(c.collect(&base, |_, _| Some(None)));
    assert_eq!(c.submissions[0].snapshot.ids, [0, 7]);
    assert_eq!(c.submissions[0].snapshot.metadata.materials.get(), r#"{"car":{"r":1, "g":2}}"#);
    let frame = FrameId { window: c.view.window_id().into(), present: 1 };
    assert!(c.snapshot(&frame, &base).is_none());
    assert_eq!(c.guard_sequence(&frame, &base), Err(()));
    slot(&c, &base, 2, &[8]);
    assert!(c.collect(&base, |_, _| Some(None)));
    assert_eq!(c.submissions[0].snapshot.ids, [0, 7]);
    let mut changed = base.clone();
    changed.generation += 1;
    assert!(!c.collect(&changed, |_, _| Some(None)));
    assert!(!c.collect(&base, |_, _| Some(None)));
    c.reattest(base.clone());
    assert!(!c.collect(&base, |_, _| Some(None)));
}

#[test]
fn unknown_ids_and_unpublished_or_oversized_slots_are_dropped() {
    let (mut c, _peer, base) = setup();
    slot(&c, &base, 1, &[999]);
    assert!(!c.collect(&base, |_, _| Some(None)));
    slot(&c, &base, 2, &[0]);
    c.mailbox.write_all_at(&1u32.to_le_bytes(), 8).unwrap();
    assert!(!c.collect(&base, |_, _| Some(None)));
    c.mailbox.write_all_at(&2u32.to_le_bytes(), 8).unwrap();
    c.mailbox.write_all_at(&u32::MAX.to_le_bytes(), 12).unwrap();
    assert!(!c.collect(&base, |_, _| Some(None)));
}

#[test]
fn metadata_needs_matching_provider_digest_and_disappears_on_loss() {
    use sha2::{Digest, Sha256};
    let (mut c, peer, base) = setup();
    slot(&c, &base, 1, &[0, 7]);
    assert!(c.collect(&base, |_, _| Some(None)));
    let server = std::thread::spawn(move || {
        let fd = peer.as_raw_fd();
        let digest: [u8; 32] = Sha256::digest([255u8; 8]).into();
        for request in 0..6 {
            let mut input = [0u8; 8];
            assert_eq!(unsafe { libc::recv(fd, input.as_mut_ptr().cast(), input.len(), 0) }, 8);
            let words: [u32; 13] = [1, 0, 2, 1, 2, 1, 2, 1, 0, 0, 2, 1, 40];
            let mut reply = Vec::new();
            for word in words { reply.extend_from_slice(&word.to_ne_bytes()); }
            reply.extend_from_slice(&1u64.to_ne_bytes());
            reply.extend_from_slice(if request < 2 { &[0; 32] } else { &digest });
            assert_eq!(unsafe { libc::send(fd, reply.as_ptr().cast(), reply.len(), 0) }, reply.len() as isize);
        }
    });
    assert!(c.latest(&base).is_none());
    let frame = c.latest(&base).unwrap().frame;
    let saved = c.snapshot(&frame, &base).unwrap().clone();
    assert_eq!(c.guard_sequence(&frame, &base), Ok(Some(1)));
    server.join().unwrap();
    assert!(c.snapshot(&frame, &base).is_none());
    assert_eq!(c.guard_sequence(&frame, &base), Err(()));
    assert_eq!(saved.ids, [0, 7]);
}

#[test]
fn confirms_exact_captured_sequence_when_provider_has_advanced() {
    use sha2::{Digest, Sha256};
    let (mut c, peer, base) = setup();
    slot(&c, &base, 1, &[0, 7]);
    assert!(c.collect(&base, |_, _| Some(None)));
    let server = std::thread::spawn(move || {
        let fd = peer.as_raw_fd();
        let digest: [u8; 32] = Sha256::digest([255u8; 8]).into();
        for _ in 0..4 {
            let mut input = [0u8; 8];
            assert_eq!(unsafe { libc::recv(fd, input.as_mut_ptr().cast(), input.len(), 0) }, 8);
            let requested = u64::from_ne_bytes(input);
            let present = if requested == 0 { 2 } else { requested };
            assert!(present == 1 || present == 2);
            let words: [u32; 13] = [present as u32, 0, 2, 1, 2, 1, 2, 1, 0, 0, 2, 1, 40];
            let mut reply = Vec::new();
            for word in words { reply.extend_from_slice(&word.to_ne_bytes()); }
            reply.extend_from_slice(&present.to_ne_bytes());
            reply.extend_from_slice(&digest);
            assert_eq!(unsafe { libc::send(fd, reply.as_ptr().cast(), reply.len(), 0) }, reply.len() as isize);
        }
    });
    let frame = c.latest(&base).unwrap().frame;
    assert_eq!(frame.present, 1);
    assert_eq!(c.snapshot(&frame, &base).unwrap().sequence, 1);
    server.join().unwrap();
}
