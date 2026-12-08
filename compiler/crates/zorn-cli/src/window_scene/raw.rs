//! A trusted frontend's view of one raw window. The inherited endpoint opts that
//! window in; the provider confirms the transport sequence and pixel digest.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::navigation_index::{Base, Refusal};

use super::{Binding, Bounds, FrameId, FrameSource, Lookup, ObservedFrame, Presented, query};

const WORDS: usize = 13;
const HEADER_BYTES: usize = WORDS * size_of::<u32>();
const PROOF_BYTES: usize = size_of::<u64>() + 32;
const METADATA_MAX: usize = 32768;
const RETAINED_MAX: usize = 8;
const RETAINED_BYTES: usize = 64 * 1024 * 1024;

struct Submission {
    seq: u64,
    frame: RawFrameEvidence,
}

/// Evidence prepared from the same render that supplies a raw RGBA submission.
#[derive(Clone)]
pub struct RawFrameEvidence {
    digest: [u8; 32],
    bytes: usize,
    evidence: ObservedFrame,
}

impl RawFrameEvidence {
    /// Validate and prepare one published render before submitting its pixels.
    /// Each ID has an unattributed entry or nonempty roles for one object. Both
    /// planes and all bindings must come from the same render and published base.
    pub fn prepare(
        size: [u32; 2],
        rgba: Vec<u8>,
        ids: Vec<u32>,
        bindings: Vec<Option<Vec<Binding>>>,
        base: &Base,
    ) -> Option<Self> {
        // Count metadata without allocating an unbounded JSON buffer.
        struct Budget(usize);
        impl Write for Budget {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0 = self.0.checked_add(data.len()).filter(|n| *n <= METADATA_MAX)
                    .ok_or_else(|| io::Error::other("pixel metadata exceeds its budget"))?;
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }
        let mut metadata = Budget(0);
        serde_json::to_writer(&mut metadata, &bindings).ok()?;
        let planes = ids.len().checked_mul(size_of::<u32>())?.checked_add(rgba.len())?;
        if planes > 16 * 1024 * 1024 { return None; }
        let bytes = planes.checked_add(metadata.0)?;
        let digest = Sha256::digest(&rgba).into();
        let evidence = ObservedFrame::from_pixels(size, base.clone(), ids, bindings, &rgba)?;
        Some(Self { digest, bytes, evidence })
    }
}

/// The observation endpoint for one explicitly opted-in raw window.
///
/// The trusted frontend must bind a successful submission to the pixel IDs and
/// published base captured for that same submission. The provider verifies the
/// sequence and pixel bytes after display; it cannot infer semantic IDs itself.
pub struct RawFrameView {
    window: String,
    socket: Option<OwnedFd>,
    last_seq: u64,
    bytes: usize,
    submissions: VecDeque<Submission>,
}

impl RawFrameView {
    /// Create a private observation channel. Pass the second endpoint to the host
    /// as `ZORN_WINDOW_OBSERVATION_FD`, inheriting it across exec without CLOEXEC;
    /// the host consumes it on the next successfully queued raw window open.
    /// Drop every frontend copy of that endpoint after launching the host.
    pub fn channel() -> io::Result<(Self, OwnedFd)> {
        let mut random = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let window = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut fds = [-1; 2];
        // Both descriptors are new and immediately transferred to OwnedFd.
        if unsafe {
            libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr())
        } < 0 {
            return Err(io::Error::last_os_error());
        }
        let view = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let provider = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        let timeout = libc::timeval { tv_sec: 1, tv_usec: 0 };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            if unsafe {
                libc::setsockopt(view.as_raw_fd(), libc::SOL_SOCKET, option, ptr::from_ref(&timeout).cast(), size_of::<libc::timeval>() as _)
            } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((Self { window, socket: Some(view), last_seq: 0, bytes: 0, submissions: VecDeque::new() }, provider))
    }

    pub fn window_id(&self) -> &str {
        &self.window
    }

    /// Associate prepared evidence with a *successful* `zorn_window_present`.
    /// `seq` is that window's consecutive successful transport sequence, starting
    /// at one. Never call this for EAGAIN or another failed submission. Pass None
    /// for a trial, unobserved, or over-budget submission. No later frame can reuse
    /// `seq`; false means the observation was not retained.
    pub fn record_accepted(&mut self, seq: u64, frame: Option<RawFrameEvidence>) -> bool {
        if self.socket.is_none() || seq == 0 || seq <= self.last_seq {
            return false;
        }
        self.last_seq = seq;
        let Some(frame) = frame else { return false };
        while self.submissions.len() >= RETAINED_MAX || self.bytes > RETAINED_BYTES - frame.bytes {
            if let Some(old) = self.submissions.pop_front() {
                self.bytes -= old.frame.bytes;
            }
        }
        self.bytes += frame.bytes;
        self.submissions.push_back(Submission { seq, frame });
        true
    }

    /// Discover a confirmed presentation and its exact window transform.
    pub fn latest(&mut self) -> Option<Presented> {
        self.read(0).map(|(presented, _)| presented)
    }

    /// Discover a confirmed presentation and the provider's raw transport sequence.
    /// The caller must still pair that sequence with the exact accepted render.
    pub fn latest_submission(&mut self) -> Option<(Presented, u64)> {
        self.read(0).and_then(|(presented, proof)| proof.map(|(seq, _)| (presented, seq)))
    }

    /// Discover a particular presentation and its raw transport sequence.
    /// Presentation zero is reserved for `latest_submission`.
    pub fn submission(&mut self, present: u64) -> Option<(Presented, u64)> {
        if present == 0 { return None; }
        self.read(present).and_then(|(presented, proof)| proof.map(|(seq, _)| (presented, seq)))
    }

    /// Serve one read-only §8.8 visual request for this window.
    pub fn query(&mut self, request: &[u8], current: &Base, authorized: impl FnOnce(&str) -> bool) -> Result<Value, Refusal> {
        query::serve(self, request, current, authorized)
    }

    fn read(&mut self, present: u64) -> Option<(Presented, Option<(u64, [u8; 32])>)> {
        let fd = self.socket.as_ref()?.as_raw_fd();
        let request = [present as u32, (present >> 32) as u32];
        let sent = unsafe { libc::send(fd, request.as_ptr().cast(), size_of::<[u32; 2]>(), libc::MSG_NOSIGNAL) };
        if sent != size_of::<[u32; 2]>() as isize {
            self.invalidate();
            return None;
        }
        let mut bytes = [0u8; HEADER_BYTES + PROOF_BYTES];
        let n = unsafe { libc::recv(fd, bytes.as_mut_ptr().cast(), bytes.len(), libc::MSG_TRUNC) };
        if n < HEADER_BYTES as isize || n as usize > bytes.len() {
            self.invalidate();
            return None;
        }
        let mut header = [0u32; WORDS];
        for (word, octets) in header.iter_mut().zip(bytes[..HEADER_BYTES].chunks_exact(4)) {
            *word = u32::from_ne_bytes(octets.try_into().expect("four bytes"));
        }
        if header == [0; WORDS] && n as usize == HEADER_BYTES {
            return None;
        }
        let [lo, hi, fw, fh, ww, wh, ow, oh, x, y, w, h, count] = header;
        let observed = u64::from(hi) << 32 | u64::from(lo);
        let pixels = u64::from(fw) * u64::from(fh);
        if observed == 0 || (present != 0 && present != observed) || fw == 0 || fh == 0
            || pixels > u64::from(u32::MAX) / 4
            || [ww, wh, ow, oh].into_iter().any(|d| d > i32::MAX as u32)
            || w == 0 || h == 0 || w > ow || h > oh || x > ow - w || y > oh - h
            || !matches!(count as usize, 0 | PROOF_BYTES)
            || n as usize != HEADER_BYTES + count as usize
        {
            self.invalidate();
            return None;
        }
        let presentation = Presented {
            frame: FrameId { window: self.window.clone(), present: observed },
            framebuffer: [fw, fh], window_size: [ww, wh], output_size: [ow, oh],
            viewport: Bounds { x, y, width: w, height: h },
        };
        let proof = if count == 0 {
            None
        } else {
            let seq = u64::from_ne_bytes(bytes[HEADER_BYTES..HEADER_BYTES + 8].try_into().expect("eight bytes"));
            if seq == 0 {
                self.invalidate();
                return None;
            }
            let digest = bytes[HEADER_BYTES + 8..].try_into().expect("digest");
            Some((seq, digest))
        };
        Some((presentation, proof))
    }

    fn invalidate(&mut self) {
        self.socket = None;
        self.submissions.clear();
        self.bytes = 0;
    }
}

impl FrameSource for RawFrameView {
    fn window_id(&self) -> &str { &self.window }

    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
        if frame.window != self.window || frame.present == 0 {
            return Lookup::Missed;
        }
        let Some((presented, Some((seq, digest)))) = self.read(frame.present) else {
            return Lookup::Missed;
        };
        match self.submissions.iter().find(|s| s.seq == seq && s.frame.digest == digest
            && s.frame.evidence.size() == presented.framebuffer && s.frame.evidence.base() == base)
        {
            Some(submission) => Lookup::Found(submission.frame.evidence.clone()),
            None => Lookup::Missed,
        }
    }
}

#[cfg(test)]
#[path = "../../../../../examples/frame-pick/raw_fixture.rs"]
mod fixture;
