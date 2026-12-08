use std::sync::Arc;

use crate::navigation_index::Base;

use super::{Binding, DRAWABLES_MAX, DrawEvidence, Evidence, ObservedDraw, ObservedFrame, Point, query};

// The two planes together are limited to 16 MiB per observation.
const PIXELS_MAX: usize = 16 * 1024 * 1024 / 8;

#[derive(Debug)]
pub(super) struct Pixels {
    ids: Box<[u32]>,
    bindings: Box<[Option<Vec<Binding>>]>,
    // IDs with at least one winning pixel.
    visible: Vec<u32>,
}

impl ObservedFrame {
    pub(super) fn from_pixels(
        size: [u32; 2],
        base: Base,
        ids: Vec<u32>,
        bindings: Vec<Option<Vec<Binding>>>,
        rgba: &[u8],
    ) -> Option<Self> {
        let count = (size[0] as usize).checked_mul(size[1] as usize)?;
        if count == 0 || count > PIXELS_MAX || ids.len() != count
            || rgba.len() != count.checked_mul(4)? || bindings.len() > DRAWABLES_MAX
            || !query::valid_pixel_metadata(&base, &bindings)
        {
            return None;
        }
        let mut seen = vec![false; bindings.len()];
        for &id in &ids {
            if id != 0 {
                *seen.get_mut((id - 1) as usize)? = true;
            }
        }
        let visible = seen.into_iter().enumerate().filter_map(|(id, seen)| {
            seen.then_some((id + 1) as u32)
        }).collect();
        Some(Self {
            size,
            evidence: Evidence { base, draws: Vec::<DrawEvidence>::new() },
            pixels: Some(Arc::new(Pixels {
                ids: ids.into_boxed_slice(),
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

    fn extend_bindings<'a>(&'a self, id: u32, result: &mut Vec<Option<&'a Binding>>) {
        match &self.bindings[(id - 1) as usize] {
            Some(bindings) => result.extend(bindings.iter().map(Some)),
            None => result.push(None),
        }
    }

    pub(super) fn visible_bindings(&self, size: [u32; 2], at: Option<Point>) -> Vec<Option<&Binding>> {
        let mut result = Vec::new();
        if let Some(at) = at {
            if let Some(index) = self.index(size, at) {
                let id = self.ids[index];
                if id != 0 {
                    self.extend_bindings(id, &mut result);
                }
            }
        } else {
            for &id in &self.visible {
                self.extend_bindings(id, &mut result);
            }
        }
        result
    }

    fn draws(bindings: Vec<Option<&Binding>>) -> Vec<ObservedDraw> {
        bindings.into_iter().map(|binding| ObservedDraw {
            bounds: None,
            rgba: None,
            opaque: None,
            binding: binding.cloned(),
        }).collect()
    }

    pub(super) fn draws_at(&self, size: [u32; 2], at: Point) -> Vec<ObservedDraw> {
        Self::draws(self.visible_bindings(size, Some(at)))
    }

    pub(super) fn visible_draws(&self, size: [u32; 2]) -> Vec<ObservedDraw> {
        Self::draws(self.visible_bindings(size, None))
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

    fn binding(index: u32) -> Option<Vec<Binding>> {
        Some(vec![Binding { object: ObjectId { space: "objects".into(), index, generation: 1 }, role: "fill".into(), owner: None }])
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
        let frame = ObservedFrame::from_pixels([3, 1], base(), vec![2, 1, 0], vec![binding(10), binding(20), binding(30)], &[7; 12]).unwrap();
        let draw = &frame.draws_at(Point { x: 0, y: 0 })[0];
        assert_eq!(draw.binding.as_ref().unwrap().object.index, 20);
        assert_eq!((draw.bounds, draw.rgba, draw.opaque), (None, None, None));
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
        let mut front = binding(2).unwrap().remove(0);
        front.owner = Some(super::super::Owner::SharedAsset {
            asset: "material".into(), revision: "b".repeat(64), member: "color".into(),
        });
        let frame = ObservedFrame::from_pixels(
            [1, 1], base(), vec![2], vec![binding(1), Some(vec![front])], &[1, 2, 3, 255],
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
        assert!(ObservedFrame::from_pixels([0, 1], base(), vec![], vec![], &[]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![2], vec![binding(1)], &[0; 4]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![binding(1)], &[0; 3]).is_none());
        assert!(ObservedFrame::from_pixels([u32::MAX, u32::MAX], base(), vec![], vec![], &[]).is_none());
        let mut invalid = binding(1).unwrap();
        invalid[0].object.generation = 0;
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(invalid)], &[0; 4]).is_none());
        let frame = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![None], &[0; 4]).unwrap();
        assert_eq!(query(&mut Source(frame), &base(), Some(Point { x: 0, y: 0 }))["status"], "ambiguous");
    }

    #[test]
    fn multiple_roles_are_bounded_and_do_not_invent_draw_evidence() {
        let mut group = binding(1).unwrap();
        group[0].owner = Some(super::super::Owner::SharedAsset {
            asset: "material".into(), revision: "b".repeat(64), member: "color".into(),
        });
        let mut second = group[0].clone();
        second.role = "producer".into();
        second.owner = Some(super::super::Owner::Producer {
            function: crate::navigation_index::Def { kind: crate::navigation_index::DefKind::Function, name: "shade".into() },
        });
        group.push(second.clone());
        let frame = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(group.clone())], &[12, 34, 56, 255]).unwrap();
        let mut source = Source(frame);
        let point = query(&mut source, &base(), Some(Point { x: 0, y: 0 }));
        assert_eq!(point["items"][0]["roles"], json!(["fill", "producer"]));
        let request = |select: Value| json!({"schema":crate::observation_edit::SCHEMA, "base":base(),
            "frame":{"window":"window","present":1}, "select":select});
        let locate = |source: &mut Source, select: Value| crate::observation_edit::select_frame(
            source, &serde_json::to_vec(&request(select)).unwrap(), &base(), |_| true).unwrap();
        let at = json!({"x":0,"y":0});
        let result = locate(&mut source, json!({"role":"producer","at":at}));
        assert_eq!(result["status"], "ok");
        assert_eq!((result["target"]["bounds"].clone(), result["target"]["rgba"].clone()), (Value::Null, Value::Null));
        assert_eq!(locate(&mut source, json!({"role":"absent","at":at}))["status"], "no_match");
        assert_eq!(locate(&mut source, json!({"role":"fill","region":"left"}))["status"], "unsupported");
        assert_eq!(locate(&mut source, json!({"role":"fill","color":"#0c2238"}))["status"], "unsupported");
        assert_eq!(locate(&mut source, json!({"role":"fill"}))["status"], "unsupported");
        let mut competing = group.clone();
        let mut other_owner = competing[0].clone();
        other_owner.owner = competing[1].owner.clone();
        competing.push(other_owner);
        let ambiguous = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(competing)], &[0; 4]).unwrap();
        assert_eq!(locate(&mut Source(ambiguous), json!({"role":"fill","at":at}))["status"], "ambiguous");
        let mut conflicting = group.clone();
        let mut no_owner = conflicting[0].clone();
        no_owner.owner = None;
        conflicting.push(no_owner);
        let ambiguous = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(conflicting)], &[0; 4]).unwrap();
        assert_eq!(locate(&mut Source(ambiguous), json!({"role":"fill","at":at}))["status"], "ambiguous");
        let no_owner = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![binding(1)], &[0; 4]).unwrap();
        assert_eq!(locate(&mut Source(no_owner), json!({"role":"fill","at":at}))["status"], "no_match");
        let unattributed = ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![None], &[0; 4]).unwrap();
        assert_eq!(locate(&mut Source(unattributed), json!({"role":"fill","at":at}))["status"], "ambiguous");
        let max = vec![binding(1).unwrap()[0].clone(); 128];
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(max)], &[0; 4]).is_some());
        let mut oversized = binding(1).unwrap()[0].clone();
        oversized.owner = Some(super::super::Owner::Instance {
            field: crate::navigation_index::Def { kind: crate::navigation_index::DefKind::Field, name: "x".repeat(20000) },
            place: "x".into(), type_hash: "a".repeat(64),
        });
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(vec![oversized.clone(), oversized])], &[0; 4]).is_none());
        second.object.index = 2;
        group.push(second);
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(group)], &[0; 4]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(vec![])], &[0; 4]).is_none());
        let too_many = vec![binding(1).unwrap()[0].clone(); 129];
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![Some(too_many)], &[0; 4]).is_none());
        assert!(ObservedFrame::from_pixels([1, 1], base(), vec![1], vec![None; 129], &[0; 4]).is_none());
    }
}
