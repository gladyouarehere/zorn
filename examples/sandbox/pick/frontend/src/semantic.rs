//! Bind an explicitly attested sandbox renderer's captured IDs to their typed owners.

use serde::Deserialize;
use serde_json::{json, Value};
use zorn_cli::client::raw_field;
use zorn_cli::navigation_index::{Base, Def, DefKind};
use zorn_cli::observation_edit::{material_revision, MaterialBinding, NamedObjectBinding, OwnerCheck, StateBindings};
use zorn_cli::window_scene::{Binding, ObjectId, Owner};

use crate::Metadata;

const ENTITIES: [&str; 9] = ["terrain", "house", "tree_a_trunk", "tree_a_crown", "tree_b_trunk", "tree_b_crown", "car", "person", "sun"];
const MATERIALS: [(&str, &str); 7] = [("Terrain", "terrain"), ("House", "house"), ("Trunk", "trunk"), ("Leaves", "leaves"), ("Car", "car"), ("Person", "person"), ("Sun", "sun")];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Color { x: f32, y: f32, z: f32 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Material { base_color: Color, emissive: f32 }

fn material_valid(raw: &str) -> bool {
    serde_json::from_str::<Material>(raw).is_ok_and(|m| {
        [m.base_color.x, m.base_color.y, m.base_color.z, m.emissive].iter().all(|v| v.is_finite())
    })
}

fn function(name: &str) -> Def { Def { kind: DefKind::Function, name: name.into() } }

/// The base and type hash are supplied by the caller after attesting the renderer and host.
pub struct Semantics {
    pub bindings: StateBindings,
    base: Base,
    override_type_hash: String,
}

impl Semantics {
    pub fn new(base: Base, override_type_hash: String) -> Self {
        let mut bindings = StateBindings::default();
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(0, NamedObjectBinding {
            root: "world".into(), shared_assets: Default::default(),
            producer_roles: [("background".into(), function("draw_world"))].into_iter().collect(),
        });
        for (index, name) in ENTITIES.iter().enumerate() {
            let shared_assets = MATERIALS.iter().map(|(variant, asset)| ((*asset).into(), vec![
                OwnerCheck { path: "material".into(), value: json!(variant) },
                OwnerCheck { path: "material_override".into(), value: Value::Null },
            ])).collect();
            objects.insert(index as u32 + 1, NamedObjectBinding {
                root: format!("world.{name}"), shared_assets,
                producer_roles: [("brightness".into(), function("surface"))].into_iter().collect(),
            });
        }
        bindings.named_spaces.insert("world".into(), objects);
        for (_, asset) in MATERIALS {
            bindings.materials.insert(asset.into(), MaterialBinding { path: format!("world.materials.{asset}") });
        }
        Self { bindings, base, override_type_hash }
    }

    /// Reject malformed capture data; imported models have no stable editable lifetime.
    pub fn bind(&self, id: u32, metadata: &Metadata) -> Option<Option<Vec<Binding>>> {
        if metadata.objects.len() != 9 || metadata.models.len() > 32 { return None; }
        for n in 1..=9 {
            let mut matching = metadata.objects.iter().filter(|o| o.id == n);
            let object = matching.next()?;
            if matching.next().is_some() { return None; }
            let mesh: String = serde_json::from_str(object.mesh.get()).ok()?;
            if !matches!(mesh.as_str(), "Terrain" | "Box" | "Cylinder" | "Sphere") { return None; }
            let variant: String = serde_json::from_str(object.material.get()).ok()?;
            if !MATERIALS.iter().any(|(v, _)| *v == variant) { return None; }
            let value: Value = serde_json::from_str(object.material_override.get()).ok()?;
            if !value.is_null() {
                let some = raw_field(object.material_override.get(), &["some"]).ok()??;
                if value.as_object()?.len() != 1 || !material_valid(some.get()) { return None; }
            }
        }
        for (_, asset) in MATERIALS {
            let raw = raw_field(metadata.materials.get(), &[asset]).ok()??;
            if !material_valid(raw.get()) { return None; }
        }
        let materials: Value = serde_json::from_str(metadata.materials.get()).ok()?;
        if materials.as_object()?.len() != MATERIALS.len() { return None; }
        for model in &metadata.models {
            if !(1000..1032).contains(&model.id) || metadata.models.iter().filter(|m| m.id == model.id).count() != 1 || !material_valid(model.material.get()) { return None; }
        }
        if id >= 1000 {
            return metadata.models.iter().any(|m| m.id == id).then_some(None);
        }
        if id > 9 { return None; }
        let object = ObjectId { space: "world".into(), index: id, generation: self.base.generation };
        let binding = |role: &str, owner: Owner| Binding { object: object.clone(), role: role.into(), owner: Some(owner) };
        if id == 0 {
            return Some(Some(vec![binding("background", Owner::Producer { function: function("draw_world") })]));
        }
        let captured = metadata.objects.iter().find(|o| o.id == id)?;
        let override_owner = Owner::Instance {
            field: Def { kind: DefKind::Field, name: "Entity.material_override".into() },
            place: "material_override".into(), type_hash: self.override_type_hash.clone(),
        };
        let effective = if captured.material_override.get().trim() == "null" {
            let variant: String = serde_json::from_str(captured.material.get()).ok()?;
            let asset = MATERIALS.iter().find(|(v, _)| *v == variant)?.1;
            let raw = raw_field(metadata.materials.get(), &[asset]).ok()??;
            Owner::SharedAsset { asset: asset.into(), revision: material_revision(raw.get()), member: "base_color".into() }
        } else { override_owner.clone() };
        Some(Some(vec![binding("override", override_owner), binding("material", effective),
            binding("brightness", Owner::Producer { function: function("surface") })]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Metadata {
        let objects: Vec<_> = (1..=9).map(|id| json!({"id":id,"mesh":"Box","material":"Car","override":null})).collect();
        let material = json!({"base_color":{"x":0.1,"y":0.2,"z":0.3},"emissive":0.0});
        let materials: serde_json::Map<String, Value> = MATERIALS.iter().map(|(_, name)| ((*name).into(), material.clone())).collect();
        serde_json::from_value(json!({"names":["sky","a","b","c","d","e","f","g","h","sun"],"objects":objects,"materials":materials,"models":[]})).unwrap()
    }
    fn semantics() -> Semantics {
        Semantics::new(Base { target: "host".into(), generation: 7, ir_hash: "a".repeat(64), commit_id: None }, "checked".into())
    }
    #[test]
    fn named_slots_and_scopes() {
        let s = semantics(); let m = fixture();
        let sky = s.bind(0, &m).unwrap().unwrap();
        assert_eq!(sky[0].role, "background");
        assert_eq!(sky[0].owner, Some(Owner::Producer { function: function("draw_world") }));
        assert_eq!(s.bindings.named_spaces["world"][&0].root, "world");
        for id in 1..=9 {
            let b = s.bind(id, &m).unwrap().unwrap();
            assert_eq!(b[0].object.generation, 7);
            assert_eq!(s.bindings.named_spaces["world"][&id].root, format!("world.{}", ENTITIES[id as usize - 1]));
            assert_eq!(b.iter().map(|b| b.role.as_str()).collect::<Vec<_>>(), ["override", "material", "brightness"]);
            assert!(matches!(b[0].owner, Some(Owner::Instance { .. })));
            assert!(matches!(b[1].owner, Some(Owner::SharedAsset { .. })));
            assert_eq!(b[2].owner, Some(Owner::Producer { function: function("surface") }));
            assert_eq!(s.bindings.named_spaces["world"][&id].shared_assets.len(), 7);
        }
    }
    #[test]
    fn remapping_override_and_exact_revision() {
        let s = semantics(); let mut m = fixture();
        m.objects[0].material = serde_json::value::RawValue::from_string("\"Trunk\"".into()).unwrap();
        let raw = r#"{"base_color": {"x":0.1,"y":0.2,"z":0.3}, "emissive":0.0}"#;
        let mut materials: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> = serde_json::from_str(m.materials.get()).unwrap();
        materials.insert("trunk".into(), serde_json::value::RawValue::from_string(raw.into()).unwrap());
        m.materials = serde_json::value::RawValue::from_string(serde_json::to_string(&materials).unwrap()).unwrap();
        let b = s.bind(1, &m).unwrap().unwrap();
        assert_eq!(b[1].owner, Some(Owner::SharedAsset { asset: "trunk".into(), revision: material_revision(raw), member: "base_color".into() }));
        m.objects[0].material_override = serde_json::value::RawValue::from_string(format!("{{\"some\":{raw}}}")).unwrap();
        let b = s.bind(1, &m).unwrap().unwrap();
        assert_eq!(b[1].owner, b[0].owner);
    }
    #[test]
    fn malformed_unknown_and_imported() {
        let s = semantics(); let mut m = fixture();
        assert!(s.bind(10, &m).is_none());
        assert!(s.bind(1000, &m).is_none());
        m.models.push(serde_json::from_value(json!({"id":1000,"name":"import","material":{"base_color":{"x":0,"y":0,"z":0},"emissive":0}})).unwrap());
        assert_eq!(s.bind(1000, &m), Some(None));
        m.objects[0].material = serde_json::value::RawValue::from_string("\"Unknown\"".into()).unwrap();
        assert!(s.bind(1, &m).is_none());
        assert!(s.bind(0, &m).is_none());
    }
}
