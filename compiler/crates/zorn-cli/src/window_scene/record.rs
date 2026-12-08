//! Retained presentations recorded by a frontend that renders without the window provider,
//! and by tests (DESIGN.md §8.8.2). The same evidence rules and bounds apply: at most the eight
//! most recent presentations per window, whole observations dropped when over budget, and no
//! nearest or latest substitute for a missing one.

use std::collections::VecDeque;
use std::io;

use serde_json::Value;

use crate::navigation_index::{Base, Refusal};

use super::{
    Drawable, Evidence, FrameId, FrameSource, Lookup, ObservedFrame, compose, query,
};

/// The §8.8 bound on retained presentations per opted-in window.
const RETAINED: usize = 8;

pub struct RecordedFrames {
    window: String,
    opted_in: bool,
    open: bool,
    presented: u64,
    retained: VecDeque<(u64, [u32; 2], Option<Evidence>)>,
}

impl RecordedFrames {
    /// A window lifetime with a fresh opaque ID. `opted_in: false` records no evidence, and the
    /// window then reports `unsupported_renderer`.
    pub fn new(window: &str, opted_in: bool) -> io::Result<Self> {
        let valid = (1..=64).contains(&window.len())
            && window.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        if !valid {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        Ok(Self { window: window.into(), opted_in, open: true, presented: 0, retained: VecDeque::new() })
    }

    /// Record one confirmed presentation of `draws`. Pass a base only for a scene captured from
    /// that published incarnation and generation. Returns the presentation's frame ID.
    pub fn present(
        &mut self,
        size: [u32; 2],
        background: [u8; 3],
        draws: &[Drawable],
        published: Option<&Base>,
    ) -> io::Result<FrameId> {
        if !self.open {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        }
        let (_, evidence) = compose(size, background, draws, published.filter(|_| self.opted_in))?;
        self.presented = self.presented.checked_add(1).ok_or_else(|| io::Error::other("presentation counter exhausted"))?;
        if self.retained.len() == RETAINED {
            self.retained.pop_front();
        }
        self.retained.push_back((self.presented, size, evidence));
        Ok(FrameId { window: self.window.clone(), present: self.presented })
    }

    /// Close the window: every retained observation is discarded.
    pub fn close(&mut self) {
        self.open = false;
        self.retained.clear();
    }

    /// Serve one read-only §8.8 visual request, as `FrameView::query` does.
    pub fn query(
        &mut self,
        request: &[u8],
        current: &Base,
        authorized: impl FnOnce(&str) -> bool,
    ) -> Result<Value, Refusal> {
        query::serve(self, request, current, authorized)
    }
}

impl FrameSource for RecordedFrames {
    fn window_id(&self) -> &str {
        &self.window
    }

    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
        if frame.window != self.window || !self.open {
            return Lookup::Missed;
        }
        if !self.opted_in {
            return Lookup::Unsupported;
        }
        match self.retained.iter().find(|(present, _, _)| *present == frame.present) {
            Some((_, size, Some(evidence))) if &evidence.base == base => {
                Lookup::Found(ObservedFrame { size: *size, evidence: evidence.clone(), pixels: None })
            }
            _ => Lookup::Missed,
        }
    }
}
