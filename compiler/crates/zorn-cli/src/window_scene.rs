//! An opt-in application renderer and presentation source for DESIGN.md §8.8.
//!
//! The trusted application frontend supplies the object lifetimes, checked bindings and a
//! coherent published scene. The SDL child owns the presentation counter and retention window.
//! Only the frontend receives the observation connection. It can expose authorized JSON
//! results without passing that connection or the application socket to the reader.

mod query;
mod record;
mod pixel;
mod raw;
mod transport;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, Weak};

use serde::{Deserialize, Serialize};

use crate::navigation_index::{Base, Def};

pub use query::VisibleDrawable;
pub use record::RecordedFrames;
pub use raw::{RawFrameEvidence, RawFrameView};

const FRAME_DIM_MAX: u32 = 128;
const EVIDENCE_MAX: usize = 32768;
const DRAWABLES_MAX: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Bounds {
    fn clip(self, [w, h]: [u32; 2]) -> Self {
        Self {
            x: self.x.min(w),
            y: self.y.min(h),
            width: self.width.min(w.saturating_sub(self.x)),
            height: self.height.min(h.saturating_sub(self.y)),
        }
    }

    /// Whether the center of these bounds lies in `region`, compared in doubled coordinates
    /// so that no rounding decides membership.
    pub fn center_in(self, region: Bounds) -> bool {
        let center = |offset: u32, extent: u32| 2 * u64::from(offset) + u64::from(extent);
        let within = |c: u64, offset: u32, extent: u32| {
            c >= 2 * u64::from(offset) && c < 2 * (u64::from(offset) + u64::from(extent))
        };
        within(center(self.x, self.width), region.x, region.width)
            && within(center(self.y, self.height), region.y, region.height)
    }

    fn contains(self, at: Point) -> bool {
        at.x >= self.x
            && at.y >= self.y
            && at.x - self.x < self.width
            && at.y - self.y < self.height
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectId {
    pub space: String,
    pub index: u32,
    #[serde(rename = "gen")]
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Owner {
    Instance {
        field: Def,
        place: String,
        type_hash: String,
    },
    SharedAsset {
        asset: String,
        revision: String,
        member: String,
    },
    Producer {
        function: Def,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub object: ObjectId,
    pub role: String,
    /// None means the renderer established that this role has no editable owner.
    pub owner: Option<Owner>,
}

#[derive(Debug, Clone)]
pub struct Drawable {
    pub bounds: Bounds,
    pub rgba: [u8; 4],
    pub binding: Option<Binding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DrawEvidence {
    bounds: Bounds,
    opaque: bool,
    /// The color the renderer drew, so that a color filter selects by the renderer's
    /// own output rather than by sampling a screenshot (DESIGN.md §8.8.2).
    rgba: [u8; 4],
    binding: Option<Binding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Evidence {
    base: Base,
    draws: Vec<DrawEvidence>,
}

impl Evidence {
    fn contributors(&self, at: Point) -> impl Iterator<Item = (usize, &DrawEvidence)> {
        let mut occluded = false;
        self.draws
            .iter()
            .enumerate()
            .rev()
            .take_while(move |(_, draw)| {
                if occluded {
                    return false;
                }
                occluded = draw.opaque && draw.bounds.contains(at);
                true
            })
            .filter(move |(_, draw)| draw.bounds.contains(at))
    }

    fn visible(&self, size: [u32; 2], at: Option<Point>) -> Vec<&DrawEvidence> {
        if let Some(at) = at {
            return self.contributors(at).map(|(_, draw)| draw).collect();
        }
        let [w, h] = size;
        let mut visible = BTreeSet::new();
        for y in 0..h {
            for x in 0..w {
                visible.extend(self.contributors(Point { x, y }).map(|(i, _)| i));
            }
        }
        visible.into_iter().map(|i| &self.draws[i]).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameId {
    pub window: String,
    pub present: u64,
}

/// A presentation confirmed by the window provider. The transform belongs to this
/// specific presentation, including when a resize redraws an existing framebuffer.
#[derive(Debug, Clone)]
pub struct Presented {
    pub frame: FrameId,
    pub framebuffer: [u32; 2],
    pub window_size: [u32; 2],
    pub output_size: [u32; 2],
    pub viewport: Bounds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowPoint {
    Framebuffer(Point),
    Outside,
    UnknownTransform,
}

impl Presented {
    /// The caller associates the selection with this presentation and establishes window visibility.
    pub fn map_window_point(&self, at: Point) -> WindowPoint {
        let [ww, wh] = self.window_size;
        if ww == 0 || wh == 0 {
            return WindowPoint::UnknownTransform;
        }
        if at.x >= ww || at.y >= wh {
            return WindowPoint::Outside;
        }
        // Map the logical pixel center to a physical pixel.
        let physical = |p, logical, output| {
            (((2 * u128::from(p) + 1) * u128::from(output)) / (2 * u128::from(logical))) as u32
        };
        let pixel = Point {
            x: physical(at.x, ww, self.output_size[0]),
            y: physical(at.y, wh, self.output_size[1]),
        };
        if !self.viewport.contains(pixel) {
            return WindowPoint::Outside;
        }
        // Same integer sampling rule as the provider's window surface blit.
        let source = |offset, extent, samples| {
            (u64::from(offset) * u64::from(samples) / u64::from(extent)) as u32
        };
        WindowPoint::Framebuffer(Point {
            x: source(
                pixel.x - self.viewport.x,
                self.viewport.width,
                self.framebuffer[0],
            ),
            y: source(
                pixel.y - self.viewport.y,
                self.viewport.height,
                self.framebuffer[1],
            ),
        })
    }
}

/// The application's render connection. Dropping it closes the window.
pub struct SceneWindow {
    app: Arc<OwnedFd>,
    view: Weak<OwnedFd>,
}

/// The trusted local frontend's observation connection. Dropping it disables capture.
pub struct FrameView {
    window: String,
    app: Weak<OwnedFd>,
    view: Option<Arc<OwnedFd>>,
    /// Distinguish an open with capture disabled from a lost opted-in view.
    opted_in: bool,
}

impl SceneWindow {
    pub fn open(
        path: &Path,
        window_size: [u32; 2],
        capture: bool,
    ) -> io::Result<(Self, FrameView)> {
        if window_size.into_iter().any(|d| !(1..=8192).contains(&d)) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut random = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let window: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let (app, view) = transport::open(path, window_size, capture)?;
        let app = Arc::new(app);
        let view = view.map(Arc::new);
        Ok((
            Self {
                app: Arc::clone(&app),
                view: view.as_ref().map(Arc::downgrade).unwrap_or_default(),
            },
            FrameView {
                window,
                app: Arc::downgrade(&app),
                view,
                opted_in: capture,
            },
        ))
    }

    /// Queue the complete raster and its clipped draw evidence in one packet. Pass a base
    /// only for a scene captured from that published incarnation and generation. Trial and
    /// rolled-back scenes can still be displayed by passing None. A full socket returns
    /// WouldBlock and registers no evidence.
    pub fn present(
        &self,
        size: [u32; 2],
        background: [u8; 3],
        draws: &[Drawable],
        published: Option<&Base>,
    ) -> io::Result<()> {
        let capture = self.view.strong_count() > 0;
        let (pixels, evidence) = compose(size, background, draws, published.filter(|_| capture))?;
        let evidence = evidence
            .and_then(|e| query::encode_evidence(&e))
            .unwrap_or_default();
        transport::present(&self.app, size, &pixels, &evidence)
    }

    /// Queue opaque RGBA pixels through the same window and scaling path, without attribution.
    pub fn present_rgba(&self, size: [u32; 2], pixels: &[u8]) -> io::Result<()> {
        if size.into_iter().any(|d| !(1..=FRAME_DIM_MAX).contains(&d))
            || pixels.len() != (size[0] * size[1] * 4) as usize
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        transport::present(&self.app, size, pixels, &[])
    }

    /// Read the existing window protocol's fixed-size input/resize/error event.
    pub fn next_event(&self) -> io::Result<Option<[u32; 3]>> {
        transport::next_event(&self.app)
    }
}

/// Rasterize a scene and record its clipped draw evidence for `published`. Malformed or
/// unbounded evidence is dropped as a whole; the pixels are still produced.
fn compose(
    size: [u32; 2],
    background: [u8; 3],
    draws: &[Drawable],
    published: Option<&Base>,
) -> io::Result<(Vec<u8>, Option<Evidence>)> {
        let [w, h] = size;
        if size.into_iter().any(|d| !(1..=FRAME_DIM_MAX).contains(&d)) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut pixels =
            [background[0], background[1], background[2], 255].repeat((w * h) as usize);
        let mut evidence = published
            .filter(|_| draws.len() <= DRAWABLES_MAX)
            .map(|base| Evidence {
                base: base.clone(),
                draws: Vec::new(),
            });
        for draw in draws {
            let bounds = draw.bounds.clip(size);
            let alpha = u32::from(draw.rgba[3]);
            if alpha == 0 || bounds.width == 0 || bounds.height == 0 {
                continue;
            }
            for y in bounds.y..bounds.y + bounds.height {
                for x in bounds.x..bounds.x + bounds.width {
                    let i = ((y * w + x) * 4) as usize;
                    for (dst, src) in pixels[i..i + 3].iter_mut().zip(draw.rgba) {
                        *dst = ((u32::from(src) * alpha + u32::from(*dst) * (255 - alpha) + 127)
                            / 255) as u8;
                    }
                }
            }
            if evidence.is_some()
                && draw
                    .binding
                    .as_ref()
                    .is_some_and(|binding| !query::valid_binding(binding))
            {
                evidence = None;
            }
            if let Some(evidence) = &mut evidence {
                evidence.draws.push(DrawEvidence {
                    bounds,
                    opaque: alpha == 255,
                    rgba: draw.rgba,
                    binding: draw.binding.clone(),
                });
            }
        }
        // Keep only evidence that also fits the provider's byte budget.
        let evidence = evidence.filter(|e| query::encode_evidence(e).is_some());
        Ok((pixels, evidence))
}

/// A proven visible contribution. Raw pixel IDs do not establish draw geometry or color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedDraw {
    pub bounds: Option<Bounds>,
    pub rgba: Option<[u8; 4]>,
    pub opaque: Option<bool>,
    pub binding: Option<Binding>,
}

/// The immutable semantic evidence of one presented frame under one published base.
#[derive(Debug, Clone)]
pub struct ObservedFrame {
    size: [u32; 2],
    evidence: Evidence,
    pixels: Option<Arc<pixel::Pixels>>,
}

impl ObservedFrame {
    pub(super) fn base(&self) -> &Base {
        &self.evidence.base
    }

    pub(crate) fn is_pixel(&self) -> bool {
        self.pixels.is_some()
    }

    fn visible_bindings(&self, at: Option<Point>) -> Vec<Option<&Binding>> {
        if let Some(pixels) = &self.pixels {
            return pixels.visible_bindings(self.size, at);
        }
        self.evidence.visible(self.size, at).into_iter().map(|draw| draw.binding.as_ref()).collect()
    }

    /// The framebuffer size in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    fn observed(draw: &DrawEvidence) -> ObservedDraw {
        ObservedDraw {
            bounds: Some(draw.bounds),
            rgba: Some(draw.rgba),
            opaque: Some(draw.opaque),
            binding: draw.binding.clone(),
        }
    }

    /// Draws with proven visible coverage somewhere in the frame, in draw order.
    pub fn visible_draws(&self) -> Vec<ObservedDraw> {
        if let Some(pixels) = &self.pixels {
            return pixels.visible_draws(self.size);
        }
        self.evidence
            .visible(self.size, None)
            .into_iter()
            .map(Self::observed)
            .collect()
    }

    /// Draws with proven visible coverage at `at`, from the topmost down.
    pub fn draws_at(&self, at: Point) -> Vec<ObservedDraw> {
        if let Some(pixels) = &self.pixels {
            return pixels.draws_at(self.size, at);
        }
        self.evidence
            .contributors(at)
            .map(|(_, draw)| Self::observed(draw))
            .collect()
    }
}

/// The outcome of looking up one pinned presentation.
#[derive(Debug, Clone)]
pub enum Lookup {
    /// The window is recognized but its semantic observations are disabled.
    Unsupported,
    /// Missing, dropped, pending, evicted or captured under a different base.
    Missed,
    Found(ObservedFrame),
}

/// Serve one read-only §8.8 visual request from any retained frame source.
pub fn query_source(
    source: &mut dyn FrameSource,
    request: &[u8],
    current: &Base,
    authorized: impl FnOnce(&str) -> bool,
) -> Result<serde_json::Value, crate::navigation_index::Refusal> {
    query::serve(source, request, current, authorized)
}

/// A source of retained presentations: the provider's frame view, or recorded frames.
pub trait FrameSource: Send {
    fn window_id(&self) -> &str;
    /// The evidence of `frame` exactly, never the nearest or latest presentation.
    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup;
    /// Strict sources return the confirmed raw submission sequence, or refuse uncertain evidence.
    fn guard_sequence(&mut self, _frame: &FrameId, _base: &Base) -> Result<Option<u64>, ()> { Ok(None) }
}

impl FrameSource for FrameView {
    fn window_id(&self) -> &str {
        &self.window
    }

    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
        if frame.window == self.window && !self.opted_in && self.app.strong_count() > 0 {
            return Lookup::Unsupported;
        }
        match self.frame_evidence(frame, base) {
            Some((size, evidence)) => Lookup::Found(ObservedFrame { size, evidence, pixels: None }),
            None => Lookup::Missed,
        }
    }
}

impl FrameView {
    pub fn window_id(&self) -> &str {
        &self.window
    }

    /// Discover a presentation and its transform at the trusted frontend. Subsequent
    /// picks use its exact ID, even if a newer presentation arrives in between.
    pub fn latest(&mut self) -> Option<Presented> {
        self.read(0).map(|(presented, _)| presented)
    }

    fn read(&mut self, present: u64) -> Option<(Presented, Option<Evidence>)> {
        if self.app.strong_count() == 0 {
            self.view = None;
            return None;
        }
        let fd = self.view.as_ref()?;
        match transport::record(fd, &self.window, present) {
            Ok(record) => record,
            Err(_) => {
                // Invalidate the connection on a failed round trip. A late reply cannot
                // answer any subsequent request, even a new request for latest.
                self.view = None;
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../examples/frame-pick/fixture.rs"]
mod fixture;
