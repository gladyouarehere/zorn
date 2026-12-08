use std::sync::Arc;

use crate::navigation_index::Base;

use super::{Binding, Bounds, DRAWABLES_MAX, DrawEvidence, Evidence, ObservedDraw, ObservedFrame, Point, query};

// The two planes together are limited to 16 MiB per observation.
const PIXELS_MAX: usize = 16 * 1024 * 1024 / 8;

#[derive(Debug)]
pub(super) struct Pixels {
    ids: Box<[u32]>,
    rgba: Box<[u8]>,
    bindings: Box<[Option<Binding>]>,
    // One genuinely covered pixel per visible ID, in ID order.
    visible: Vec<(u32, usize)>,
}

impl ObservedFrame {
    pub(super) fn from_pixels(
        size: [u32; 2],
        base: Base,
        ids: Vec<u32>,
        bindings: Vec<Option<Binding>>,
        rgba: Vec<u8>,
    ) -> Option<Self> {
        let count = (size[0] as usize).checked_mul(size[1] as usize)?;
        if count == 0 || count > PIXELS_MAX || ids.len() != count
            || rgba.len() != count.checked_mul(4)? || bindings.len() > DRAWABLES_MAX
            || !query::valid_pixel_metadata(&base, &bindings)
        {
            return None;
        }
        let mut first = vec![None; bindings.len()];
        for (index, &id) in ids.iter().enumerate() {
            if id == 0 {
                continue;
            }
            let slot = first.get_mut((id - 1) as usize)?;
            if slot.is_none() {
                *slot = Some(index);
            }
        }
        let visible = first.into_iter().enumerate().filter_map(|(id, at)| {
            Some(((id + 1) as u32, at?))
        }).collect();
        Some(Self {
            size,
            evidence: Evidence { base, draws: Vec::<DrawEvidence>::new() },
            pixels: Some(Arc::new(Pixels {
                ids: ids.into_boxed_slice(),
                rgba: rgba.into_boxed_slice(),
                bindings: bindings.into_boxed_slice(),
                visible,
            })),
        })
    }
}

impl Pixels {
    fn index(&self, size: [u32; 2], at: Point) -> Option<usize> {
        (at.x < size[0] && at.y < size[1]).then(|| at.y as usize * size[0] as usize + at.x as usize)
    }

    fn binding(&self, id: u32) -> Option<&Binding> {
        self.bindings[(id - 1) as usize].as_ref()
    }

    pub(super) fn visible_bindings(&self, size: [u32; 2], at: Option<Point>) -> Vec<Option<&Binding>> {
        if let Some(at) = at {
            return self.index(size, at).and_then(|i| {
                let id = self.ids[i];
                (id != 0).then(|| self.binding(id))
            }).into_iter().collect();
        }
        self.visible.iter().map(|(id, _)| self.binding(*id)).collect()
    }

    fn draw(&self, size: [u32; 2], id: u32, index: usize) -> ObservedDraw {
        let x = (index % size[0] as usize) as u32;
        let y = (index / size[0] as usize) as u32;
        ObservedDraw {
            bounds: Bounds { x, y, width: 1, height: 1 },
            rgba: self.rgba[index * 4..index * 4 + 4].try_into().expect("validated pixel plane"),
            opaque: true,
            binding: self.binding(id).cloned(),
        }
    }

    pub(super) fn draws_at(&self, size: [u32; 2], at: Point) -> Vec<ObservedDraw> {
        self.index(size, at).and_then(|index| {
            let id = self.ids[index];
            (id != 0).then(|| self.draw(size, id, index))
        }).into_iter().collect()
    }

    pub(super) fn visible_draws(&self, size: [u32; 2]) -> Vec<ObservedDraw> {
        self.visible.iter().map(|&(id, index)| self.draw(size, id, index)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_scene::{FrameId, FrameSource, Lookup, ObjectId, query_source};
    use serde_json::{Value, json};

    fn base() -> Base {
        serde_json::from_value(json!({"target":"host", "generation":1, "ir_hash":"a".repeat(64), "commit_id":null})).unwrap()
    }

    fn binding(index: u32) -> Option<Binding> {
        Some(Binding { object: ObjectId { space: "objects".into(), index, generation: 1 }, role: "fill".into(), owner: None })
    }

    struct Source(ObservedFrame);
    impl FrameSource for Source {
        fn window_id(&self) -> &str { "window" }
        fn lookup(&mut self, _: &FrameId, _: &Base) -> Lookup { Lookup::Found(self.0.clone()) }
    }

    fn query(source: &mut Source, base: &Base, at: Option<Point>) -> Value {
        let mut selection = json!({"kind":"visible_objects", "frame":{"window":"window", "present":1}});
        if let Some(at) = at { selection["at"] = json!(at); }
        let request = json!({"schema":"zorn.navigation/v1", "base":base, "query":selection});
        query_source(source, &serde_json::to_vec(&request).unwrap(), base, |_| true).unwrap()
    }

    #[test]
    fn pixel_winners_and_hidden_objects() {
        let frame = ObservedFrame::from_pixels([3, 1], base(), vec![2, 1, 0], vec![binding(10), binding(20), binding(30)], vec![7; 12]).unwrap();
        assert_eq!(frame.draws_at(Point { x: 0, y: 0 })[0].binding.as_ref().unwrap().object.index, 20);
        assert_eq!(frame.draws_at(Point { x: 0, y: 0 })[0].rgba, [7; 4]);
        let mut source = Source(frame);
        let point = query(&mut source, &base(), Some(Point { x: 0, y: 0 }));
        assert_eq!(point["items"][0]["object"]["index"], 20);
        let all = query(&mut source, &base(), None);
        assert_eq!(all["total"], 2);
        assert!(all["items"].as_array().unwrap().iter().all(|item| item["object"]["index"] != 30));
        assert_eq!(query(&mut source, &base(), Some(Point { x: 2, y: 0 }))["status"], "no_match");
        assert_eq!(query(&mut source, &base(), Some(Point { x: 3, y: 0 }))["status"], "no_match");
        let mut other = base();
        other.generation += 1;
        assert_eq!(query(&mut source, &other, None)["status"], "frame_missed");
    }
    #[test]
    fn property_owner_follows_only_the_winning_pixel() {
        let mut front = binding(2).unwrap();
        front.owner = Some(super::super::Owner::SharedAsset {
            asset: "material".into(), revision: "b".repeat(64), member: "color".into(),
        });
        let frame = ObservedFrame::from_pixels(
            [1, 1], base(), vec![2], vec![binding(1), Some(front)], vec![1, 2, 3, 255],
        ).unwrap();
        let request = json!({
            "schema": "zorn.navigation/v1", "base": base(),
            "query": {"kind": "property_owners", "frame": {"window": "window", "present": 1},
                "at": {"x": 0, "y": 0}, "role": "fill"}
        });
        let result = query_source(&mut Source(frame), &serde_json::to_vec(&request).unwrap(), &base(), |_| true).unwrap();
        assert_eq!(result["status"], "ok");
        assert_eq!(result["items"][0]["object"]["index"], 2);
        assert_eq!(result["items"][0]["owner"]["asset"], "material");
    }


    #[test]
    fn validates_planes_and_unattributed_pixels() {
        assert!(ObservedFrame::from_pixels([0, 1], base(), vec![], vec![], vec![]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![2], vec![binding(1)], vec![0; 4]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![binding(1)], vec![0; 3]).is_none());
        assert!(ObservedFrame::from_pixels([u32::MAX, u32::MAX], base(), vec![], vec![], vec![]).is_none());
        let mut invalid = binding(1).unwrap();
        invalid.object.generation = 0;
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(invalid)], vec![0; 4]).is_none());
        let frame = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![None], vec![0; 4]).unwrap();
        assert_eq!(query(&mut Source(frame), &base(), Some(Point { x: 0, y: 0 }))["status"], "ambiguous");
    }
}
