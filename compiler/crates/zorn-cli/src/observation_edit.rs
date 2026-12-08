//! Observation-guided edits (DESIGN.md §8.8.2): resolve "the left sprite's fill" in a retained,
//! opted-in frame to exactly one typed owner, then apply the smallest change of the scope the
//! requester names through the verified mutation path.
//!
//! The trusted application frontend links this library. It holds the frame source (the window
//! provider's observation connection or recorded frames), a standalone host connection and the
//! bindings that map its renderer's object spaces and shared materials to typed live state. A
//! requester supplies only JSON: no file, line, object ID, socket or native path.

mod apply;
mod gate;
mod json;

pub use gate::FrameGate;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::client::Client;
use crate::navigation_index::{
    self, Base, Def, DefKind, IndexStore, REQUEST_LIMIT, Refusal, bad_reason, bad_request, fields,
    opaque_id, parse_base,
};
use crate::navigation_resolver;
use crate::output::Failure;
use crate::window_scene::{
    Bounds, FrameId, FrameSource, Lookup, ObjectId, ObservedFrame, Owner, Point,
};

/// The request schema of DESIGN.md §8.8.2.
pub const SCHEMA: &str = "zorn.observation-edit/v1";
const CANDIDATES_MAX: usize = 64;

/// Objects of a space are the elements of the fixed array at state path `root`; element field
/// `lifetime` (a `u64`) holds the object's `gen`, zero when no object lives there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceBinding {
    pub root: String,
    pub lifetime: String,
}

/// An in-memory shared material: the struct at state path `path`. A `member` is one of its fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialBinding {
    pub path: String,
}

/// An exact typed value that proves a named object's shared owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerCheck {
    pub path: String,
    pub value: Value,
}

/// A fixed state-field object and its generation-stable producer and shared-asset bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedObjectBinding {
    pub root: String,
    pub shared_assets: BTreeMap<String, Vec<OwnerCheck>>,
    /// Roles that always resolve to this producer for the entire pinned generation.
    pub producer_roles: BTreeMap<String, Def>,
}

/// How the frontend's renderer namespaces map to typed live state.
#[derive(Debug, Clone, Default)]
pub struct StateBindings {
    pub spaces: BTreeMap<String, SpaceBinding>,
    pub named_spaces: BTreeMap<String, BTreeMap<u32, NamedObjectBinding>>,
    pub materials: BTreeMap<String, MaterialBinding>,
}

/// The §8.8.2 revision of a shared in-memory material: the SHA-256 of the host's `state` JSON
/// encoding of its value, exactly as the host serialized it. A renderer computes its evidence
/// revision with this function from the same reply bytes.
pub fn material_revision(state_value_json: &str) -> String {
    Sha256::digest(state_value_json.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A structured refusal: a registered code, a message and machine-readable details.
#[derive(Debug, Clone, PartialEq)]
pub struct EditError {
    pub code: String,
    pub message: String,
    pub details: Value,
}

impl EditError {
    fn new(code: &str, message: impl Into<String>, details: Value) -> Self {
        EditError { code: code.into(), message: message.into(), details }
    }

    fn stale_selection(reason: &str) -> Self {
        Self::new(
            "E_NAVIGATION_STALE_SELECTION",
            format!("the visual selection no longer validates: {reason}"),
            json!({"reason": reason}),
        )
    }

    fn unsupported(reason: &str, extra: Value) -> Self {
        let mut details = json!({"reason": reason});
        if let (Some(d), Some(e)) = (details.as_object_mut(), extra.as_object()) {
            d.extend(e.clone());
        }
        Self::new("E_EDIT_UNSUPPORTED", format!("this owner cannot take an observation-guided edit: {reason}"), details)
    }

    fn stale_base(expected: &Base, actual: &Base) -> Self {
        Self::new(
            "E_NAVIGATION_STALE_BASE",
            "the pinned live base changed",
            json!({"expected": expected, "actual": actual}),
        )
    }

    /// The error as a §8.3-style object.
    pub fn to_json(&self) -> Value {
        json!({"code": self.code, "message": self.message, "details": self.details})
    }
}

impl From<Refusal> for EditError {
    fn from(refusal: Refusal) -> Self {
        let message = match refusal.code {
            "E_BAD_REQUEST" => "malformed observation-edit request",
            "E_NAVIGATION_DENIED" => "the window is outside the authorized scope",
            _ => "the request was refused",
        };
        EditError { code: refusal.code.into(), message: message.into(), details: refusal.details }
    }
}

impl From<Failure> for EditError {
    fn from(failure: Failure) -> Self {
        EditError { code: failure.code, message: failure.message, details: failure.details }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Instance,
    SharedAsset,
    Producer,
}

impl Scope {
    fn parse(value: &Value) -> Result<Self, Refusal> {
        match value.as_str() {
            Some("instance") => Ok(Scope::Instance),
            Some("shared_asset") => Ok(Scope::SharedAsset),
            Some("producer") => Ok(Scope::Producer),
            _ => Err(bad_request()),
        }
    }

    fn of(owner: &Owner) -> Self {
        match owner {
            Owner::Instance { .. } => Scope::Instance,
            Owner::SharedAsset { .. } => Scope::SharedAsset,
            Owner::Producer { .. } => Scope::Producer,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Scope::Instance => "instance",
            Scope::SharedAsset => "shared_asset",
            Scope::Producer => "producer",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Region {
    Left,
    Right,
    Top,
    Bottom,
    Rect(Bounds),
}

impl Region {
    /// Whether the draw's center is in the region. A center on the middle line of a named half
    /// is in both halves, so position alone never breaks a tie.
    fn contains(self, bounds: Bounds, [w, h]: [u32; 2]) -> bool {
        let cx = 2 * u64::from(bounds.x) + u64::from(bounds.width);
        let cy = 2 * u64::from(bounds.y) + u64::from(bounds.height);
        match self {
            Region::Left => cx <= u64::from(w),
            Region::Right => cx >= u64::from(w),
            Region::Top => cy <= u64::from(h),
            Region::Bottom => cy >= u64::from(h),
            Region::Rect(rect) => bounds.center_in(rect),
        }
    }
}

#[derive(Debug, Clone)]
struct Select {
    role: String,
    at: Option<Point>,
    region: Option<Region>,
    color: Option<([u8; 3], Option<u8>)>,
    object: Option<ObjectId>,
}

#[derive(Debug, Clone)]
enum Change {
    Value(Value),
    Patch(String),
}

#[derive(Debug, Clone)]
struct Guard {
    object: ObjectId,
    owner: Owner,
    current: Value,
}

#[derive(Debug, Clone)]
struct Request {
    base: Base,
    frame: FrameId,
    select: Select,
    select_json: Value,
    scope: Option<Scope>,
    guard: Option<Guard>,
    change: Option<Change>,
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, Refusal> {
    serde_json::from_value(value.clone()).map_err(|_| bad_request())
}

fn parse_color(value: &Value) -> Result<([u8; 3], Option<u8>), Refusal> {
    let text = value.as_str().and_then(|t| t.strip_prefix('#')).ok_or_else(bad_request)?;
    if !matches!(text.len(), 6 | 8) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad_request());
    }
    let byte = |i: usize| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| bad_request());
    let alpha = if text.len() == 8 { Some(byte(6)?) } else { None };
    Ok(([byte(0)?, byte(2)?, byte(4)?], alpha))
}

fn parse_region(value: &Value) -> Result<Region, Refusal> {
    if let Some(name) = value.as_str() {
        return match name {
            "left" => Ok(Region::Left),
            "right" => Ok(Region::Right),
            "top" => Ok(Region::Top),
            "bottom" => Ok(Region::Bottom),
            _ => Err(bad_request()),
        };
    }
    fields(value, &["x", "y", "width", "height"], &[])?;
    let rect: Bounds = decode(value)?;
    if rect.width == 0 || rect.height == 0 {
        return Err(bad_request());
    }
    Ok(Region::Rect(rect))
}

fn parse_object(value: &Value) -> Result<ObjectId, Refusal> {
    let object = fields(value, &["space", "index", "gen"], &[])?;
    Ok(ObjectId {
        space: opaque_id(&object["space"]).ok_or_else(bad_request)?,
        index: object["index"].as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(bad_request)?,
        generation: object["gen"].as_u64().filter(|&g| g != 0).ok_or_else(bad_request)?,
    })
}

fn parse_select(value: &Value) -> Result<Select, Refusal> {
    let object = fields(value, &["role"], &["at", "region", "color", "object"])?;
    if object.contains_key("at") && (object.contains_key("region") || object.contains_key("color")) {
        return Err(bad_reason("at_with_filter"));
    }
    Ok(Select {
        role: opaque_id(&object["role"]).ok_or_else(bad_request)?,
        at: object.get("at").map(|at| fields(at, &["x", "y"], &[]).and_then(|_| decode(at))).transpose()?,
        region: object.get("region").map(parse_region).transpose()?,
        color: object.get("color").map(parse_color).transpose()?,
        object: object.get("object").map(parse_object).transpose()?,
    })
}

fn parse_request(bytes: &[u8]) -> Result<Request, Refusal> {
    if bytes.len() > REQUEST_LIMIT {
        return Err(bad_request());
    }
    let value = json::parse(bytes).ok_or_else(bad_request)?;
    let object = fields(&value, &["schema", "base", "frame", "select"], &["scope", "guard", "change"])?;
    if object["schema"].as_str() != Some(SCHEMA) {
        return Err(bad_request());
    }
    let base = parse_base(&object["base"])?;
    fields(&object["frame"], &["window", "present"], &[])?;
    let frame: FrameId = decode(&object["frame"])?;
    opaque_id(&json!(frame.window)).ok_or_else(bad_request)?;
    let select_json = object["select"].clone();
    let select = parse_select(&select_json)?;
    let scope = object.get("scope").map(Scope::parse).transpose()?;
    let guard = object
        .get("guard")
        .map(|guard| -> Result<Guard, Refusal> {
            let g = fields(guard, &["base", "frame", "select", "object", "owner", "current"], &[])?;
            // A guard belongs to exactly this base, presentation and selection.
            if parse_base(&g["base"])? != base || g["frame"] != object["frame"] || g["select"] != select_json {
                return Err(bad_reason("guard"));
            }
            Ok(Guard { object: parse_object(&g["object"])?, owner: decode(&g["owner"])?, current: g["current"].clone() })
        })
        .transpose()?;
    let change = object
        .get("change")
        .map(|change| -> Result<Change, Refusal> {
            let c = change.as_object().ok_or_else(bad_request)?;
            match (c.len(), c.get("value"), c.get("patch")) {
                (1, Some(value), None) => Ok(Change::Value(value.clone())),
                (1, None, Some(patch)) => Ok(Change::Patch(patch.as_str().ok_or_else(bad_request)?.into())),
                _ => Err(bad_request()),
            }
        })
        .transpose()?;
    Ok(Request { base, frame, select, select_json, scope, guard, change })
}

/// One candidate draw (or the merged draws of one object): the evidence a requester sees.
#[derive(Debug, Clone)]
struct Candidate {
    object: Option<ObjectId>,
    owner: Option<Owner>,
    bounds: Option<Bounds>,
    rgba: Option<[u8; 4]>,
}

impl Candidate {
    fn json(&self) -> Value {
        json!({"object": self.object, "owner": self.owner, "bounds": self.bounds, "rgba": self.rgba})
    }
}

fn union(a: Bounds, b: Bounds) -> Bounds {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (u64::from(a.x) + u64::from(a.width)).max(u64::from(b.x) + u64::from(b.width));
    let bottom = (u64::from(a.y) + u64::from(a.height)).max(u64::from(b.y) + u64::from(b.height));
    Bounds { x, y, width: (right - u64::from(x)) as u32, height: (bottom - u64::from(y)) as u32 }
}

/// The value read from live state for the edited place.
#[derive(Debug, Clone)]
struct Current {
    path: String,
    ty: String,
    type_hash: String,
    value: Value,
}

/// A material's whole value at the time of the edit, whose hash is the located revision.
#[derive(Debug, Clone)]
struct Material {
    path: String,
    value: Value,
}

/// The selection made for one request, before and after reading live state.
#[derive(Debug, Clone)]
struct Located {
    base: Base,
    status: &'static str,
    reason: Option<&'static str>,
    candidates: Vec<Candidate>,
    target: Option<Candidate>,
    affected: Vec<ObjectId>,
    current: Option<Current>,
    material: Option<Material>,
    source: Option<Value>,
}

impl Located {
    fn empty(base: &Base, status: &'static str) -> Self {
        Located {
            base: base.clone(),
            status,
            reason: None,
            candidates: Vec::new(),
            target: None,
            affected: Vec::new(),
            current: None,
            material: None,
            source: None,
        }
    }

    fn owner(&self) -> Option<&Owner> {
        self.target.as_ref().and_then(|t| t.owner.as_ref())
    }

    fn json(&self, req: &Request) -> Value {
        let target = self.target.as_ref().filter(|_| matches!(self.status, "ok" | "scope_mismatch" | "unsupported"));
        let owner = target.and_then(|t| t.owner.as_ref());
        let scope = owner.map(|o| Scope::of(o).name());
        let current = self.current.as_ref().map(|c| {
            json!({"path": c.path, "type": c.ty, "type_hash": c.type_hash, "value": c.value})
        });
        let guard = (self.status == "ok").then(|| {
            json!({
                "base": self.base, "frame": req.frame, "select": req.select_json, "object": target.and_then(|t| t.object.clone()),
                "owner": owner, "current": current.as_ref().map_or(Value::Null, |c| c["value"].clone()),
            })
        });
        json!({
            "base": self.base,
            "status": self.status,
            "reason": self.reason,
            "candidates": self.candidates.iter().map(Candidate::json).collect::<Vec<_>>(),
            "target": target.map(|t| json!({
                "object": t.object, "role": req.select.role, "owner": t.owner, "bounds": t.bounds, "rgba": t.rgba,
            })),
            "scope": scope,
            "current": current,
            "affected": self.affected,
            "source": self.source,
            "persistence": owner.map(|o| if Scope::of(o) == Scope::Producer { "code" } else { "state" }),
            "guard": guard,
        })
    }
}

/// A place path: field names and fixed-array indices, as in the `state` method (§8.2).
fn valid_path(path: &str) -> bool {
    let mut rest = path;
    let mut first = true;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('[') {
            let Some((digits, tail)) = after.split_once(']') else { return false };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0')) || digits.parse::<u64>().is_err() {
                return false;
            }
            rest = tail;
        } else {
            let field = if first { rest } else { match rest.strip_prefix('.') { Some(r) => r, None => return false } };
            let end = field.find(['.', '[']).unwrap_or(field.len());
            let name = &field[..end];
            let mut bytes = name.bytes();
            if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return false;
            }
            rest = &field[end..];
        }
        first = false;
    }
    !path.is_empty()
}

fn join(root: &str, place: &str) -> String {
    if place.starts_with('[') { format!("{root}{place}") } else { format!("{root}.{place}") }
}

fn object_root(bindings: &StateBindings, object: &ObjectId, base: &Base) -> Result<(String, Option<String>), &'static str> {
    match (bindings.spaces.get(&object.space), bindings.named_spaces.get(&object.space)) {
        (Some(_), Some(_)) => Err("binding_path"),
        (Some(space), None) => {
            if !valid_path(&space.root) || !valid_path(&space.lifetime) {
                return Err("binding_path");
            }
            let root = format!("{}[{}]", space.root, object.index);
            let lifetime = join(&root, &space.lifetime);
            Ok((root, Some(lifetime)))
        }
        (None, Some(objects)) => {
            let binding = objects.get(&object.index).ok_or("no_space_binding")?;
            if !valid_path(&binding.root) {
                return Err("binding_path");
            }
            if object.generation != base.generation {
                return Err("object_not_live");
            }
            Ok((binding.root.clone(), None))
        }
        (None, None) => Err("no_space_binding"),
    }
}

fn scalar(ty: &str) -> bool {
    matches!(ty, "bool" | "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "usize" | "f32")
}

/// Only supported JSON leaves can be checked in a state transaction.
fn scalar_leaves(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) => true,
        Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
        Value::Array(items) => items.iter().all(scalar_leaves),
        Value::Object(members) => members.values().all(scalar_leaves),
        _ => false,
    }
}

fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            a == b && match (a.as_f64(), b.as_f64()) {
                (Some(a), Some(b)) if a == 0.0 && b == 0.0 => a.is_sign_negative() == b.is_sign_negative(),
                _ => true,
            }
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len()
            && a.iter().all(|(key, value)| b.get(key).is_some_and(|other| same_value(value, other))),
        _ => a == b,
    }
}

/// A resolver session of the trusted frontend over one standalone host connection. The target
/// is the identity of this connection's peer, so every check and the edit address one host
/// incarnation.
pub struct Session<'a> {
    client: &'a mut Client,
    bindings: &'a StateBindings,
    target: String,
    index: IndexStore,
}

impl<'a> Session<'a> {
    /// `index_dir` is the navigation store (§8.8.1); `None` uses its default location.
    pub fn new(client: &'a mut Client, bindings: &'a StateBindings, index_dir: Option<PathBuf>) -> Result<Self, EditError> {
        let target = navigation_resolver::target_id(client)?;
        let dir = index_dir
            .or_else(navigation_resolver::default_store_dir)
            .ok_or_else(|| EditError::new("E_IO", "no navigation store directory: set XDG_CACHE_HOME or HOME", json!({})))?;
        Ok(Session { client, bindings, target, index: IndexStore::new(dir) })
    }

    /// The opaque host-incarnation ID of this connection's peer.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// One coherent observation of the published base on this connection.
    pub fn base(&mut self) -> Result<Base, EditError> {
        Ok(navigation_resolver::observe(self.client, &self.target)?)
    }

    fn frame_current(&mut self, frames: &mut dyn FrameSource, req: &Request) -> Result<bool, EditError> {
        match frames.guard_sequence(&req.frame, &req.base) {
            Ok(None) => Ok(true),
            Ok(Some(seq)) if seq != 0 => match self.client.call("observation_watermark", json!({
                "base_ir_hash": req.base.ir_hash, "base_generation": req.base.generation,
            })) {
                Ok(reply) => reply["sequence"].as_u64().map(|current| current == seq).ok_or_else(|| EditError::new(
                    "E_TRANSPORT", "the observation watermark reply has no sequence", json!({"method": "observation_watermark"}),
                )),
                Err(error) if error.code == "E_NAVIGATION_STALE_SELECTION" && error.details["reason"] == "frame" => Ok(false),
                Err(error) => Err(self.restate_base(&req.base, error.into())),
            },
            _ => Ok(false),
        }
    }

    /// Resolve a request without `change`. Ambiguous, empty, unsupported and stale-frame outcomes
    /// are successful results; nothing is changed.
    pub fn locate(
        &mut self,
        frames: &mut dyn FrameSource,
        request: &[u8],
        authorized: impl FnOnce(&str) -> bool,
    ) -> Result<Value, EditError> {
        let req = parse_request(request)?;
        if req.change.is_some() || req.guard.is_some() {
            return Err(bad_reason("locate_with_change").into());
        }
        if !authorized(&req.frame.window) {
            return Err(denied().into());
        }
        let mut located = self.select(frames, &req)?;
        if located.status == "ok" && !self.frame_current(frames, &req)? {
            located = Located::empty(&req.base, "frame_missed");
        }
        if located.status == "ok" {
            self.enrich(&mut located, &req.select.role)?;
        }
        Ok(located.json(&req))
    }

    /// Apply a request with `scope`, `guard` and `change` as one guarded edit (§8.8.2).
    pub fn edit(
        &mut self,
        frames: &mut dyn FrameSource,
        gate: &mut FrameGate,
        request: &[u8],
        authorized: impl FnOnce(&str) -> bool,
    ) -> Result<Value, EditError> {
        let req = parse_request(request)?;
        let (Some(scope), Some(guard), Some(change)) = (req.scope, req.guard.clone(), req.change.clone()) else {
            return Err(bad_reason("edit_fields").into());
        };
        match (scope, &change) {
            (Scope::Producer, Change::Patch(_)) | (Scope::Instance | Scope::SharedAsset, Change::Value(_)) => {}
            _ => return Err(bad_reason("change_kind").into()),
        }
        if !authorized(&req.frame.window) {
            return Err(denied().into());
        }
        if let Some(commit_id) = req.base.commit_id {
            return Err(match change {
                Change::Patch(patch) => EditError::unsupported(
                    "managed_proposal",
                    json!({"proposal": {"patch": patch, "base_ir_hash": req.base.ir_hash, "commit_id": commit_id}}),
                ),
                Change::Value(_) => EditError::unsupported("managed_source_only", json!({})),
            });
        }
        // Frame: the retained presentation still yields one target, the guarded object.
        let mut located = self.select(frames, &req)?;
        let unique = matches!(located.status, "ok" | "scope_mismatch");
        if !unique || located.target.as_ref().and_then(|t| t.object.as_ref()) != Some(&guard.object)
            || !self.frame_current(frames, &req)? {
            return Err(EditError::stale_selection("frame"));
        }
        let resolved = Scope::of(located.owner().expect("a unique target has an owner"));
        if resolved != scope {
            return Err(EditError::new(
                "E_EDIT_SCOPE_MISMATCH",
                format!("the located owner is {}, not {}", resolved.name(), scope.name()),
                json!({"requested": scope.name(), "resolved": resolved.name(), "owner": located.owner()}),
            ));
        }
        // State transactions repeat mutable checks in the cell thread; producer bindings are
        // stable for the generation that the patch gate checks.
        self.enrich(&mut located, &req.select.role)?;
        match (located.status, located.reason) {
            ("ok", _) => {}
            (_, Some("object_not_live")) => return Err(EditError::stale_selection("object")),
            (_, Some("owner_changed" | "binding_type")) => return Err(EditError::stale_selection("owner")),
            (_, Some(reason)) => return Err(EditError::unsupported(reason, json!({}))),
            _ => return Err(EditError::stale_selection("frame")),
        }
        if located.owner() != Some(&guard.owner) {
            return Err(EditError::stale_selection("owner"));
        }
        let target = located.target.clone().expect("located");
        match change {
            Change::Value(value) => {
                let mut current = located.current.clone().expect("a state scope reads its place");
                if !same_value(&current.value, &guard.current) {
                    return Err(EditError::stale_selection("owner"));
                }
                current.value = guard.current.clone();
                apply::state_edit(self.client, self.bindings, &req.base, &target, scope, &current, located.material.as_ref(), &value, gate, frames, &req, &guard)
                    .map(|mut result| {
                        result["target"] = target.json();
                        result
                    })
            }
            Change::Patch(patch) => {
                let Some(Owner::Producer { function }) = located.owner() else { unreachable!("producer scope") };
                apply::producer_edit(self.client, &req.base, &function.name, &patch, gate, frames, &req, &guard).map(|mut result| {
                    result["target"] = target.json();
                    result
                })
            }
        }
        .map_err(|e| self.restate_base(&req.base, e))
    }

    /// Report a moved base with its current identity.
    fn restate_base(&mut self, pinned: &Base, error: EditError) -> EditError {
        if matches!(error.code.as_str(), "E_UNIT_STALE_BASE" | "E_PATCH_STALE_BASE") {
            // A patch text anchored to another hash is the patch's own error, not a moved base.
            return match self.base() {
                Ok(actual) if &actual != pinned => EditError::stale_base(pinned, &actual),
                Ok(_) => error,
                Err(e) => e,
            };
        }
        error
    }

    /// Base, frame and owner selection from renderer evidence only.
    fn select(&mut self, frames: &mut dyn FrameSource, req: &Request) -> Result<Located, EditError> {
        let current = self.base()?;
        select_frame_pinned(frames, req, &current)
    }

    fn state(&mut self, path: &str) -> Result<Option<(Value, String)>, EditError> {
        match self.client.call_keeping("state", json!({"path": path}), "value") {
            Ok((reply, raw)) => Ok(Some((reply, raw.map(|r| r.get().to_string()).unwrap_or_default()))),
            Err(f) if matches!(f.code.as_str(), "E_PATH_INVALID" | "E_PATH_NONE") => Ok(None),
            Err(f) => Err(f.into()),
        }
    }

    fn read_current(&mut self, path: &str) -> Result<Option<Current>, EditError> {
        Ok(self.state(path)?.map(|(reply, _)| Current {
            path: path.into(),
            ty: reply["type"].as_str().unwrap_or_default().into(),
            type_hash: reply["type_hash"].as_str().unwrap_or_default().into(),
            value: reply["value"].clone(),
        }))
    }

    /// Read the located owner's live binding: object lifetime, current value and revision, or the
    /// producer's canonical declaration. Downgrades the status when the owner is not editable.
    fn enrich(&mut self, located: &mut Located, role: &str) -> Result<(), EditError> {
        let target = located.target.clone().expect("ok has a target");
        let base = located.base.clone();
        let mut downgrade = |status, reason| {
            located.status = status;
            located.reason = Some(reason);
        };
        let owner = target.owner.as_ref().expect("ok has an owner");
        let object = target.object.as_ref().expect("an owner has an object");
        let (root, lifetime) = match object_root(self.bindings, object, &base) {
            Ok(binding) => binding,
            Err(reason) => {
                downgrade(if reason == "object_not_live" { "no_match" } else { "unsupported" }, reason);
                return Ok(());
            }
        };
        if matches!(owner, Owner::Producer { .. }) && lifetime.is_some() {
            downgrade("unsupported", "producer_lifetime");
            return Ok(());
        }
        if let Some(path) = lifetime {
            let lifetime = self.read_current(&path)?;
            if lifetime.as_ref().is_some_and(|l| l.ty != "u64") {
                downgrade("unsupported", "lifetime_type");
                return Ok(());
            }
            if lifetime.and_then(|l| l.value.as_u64()) != Some(object.generation) {
                downgrade("no_match", "object_not_live");
                return Ok(());
            }
        }
        if let Owner::Producer { function } = owner {
            if self.state(&root)?.is_none() {
                downgrade("unsupported", "binding_path");
                return Ok(());
            }
            let binding = &self.bindings.named_spaces[&object.space][&object.index];
            match binding.producer_roles.get(role) {
                None => {
                    downgrade("unsupported", "no_producer_binding");
                    return Ok(());
                }
                Some(bound) if bound != function => {
                    downgrade("no_match", "owner_changed");
                    return Ok(());
                }
                Some(_) => {}
            }
        }
        let object_binding = (object, root);
        match owner {
            Owner::Instance { place, type_hash, .. } => {
                let (_, root) = &object_binding;
                if !valid_path(place) {
                    downgrade("unsupported", "binding_path");
                    return Ok(());
                }
                let Some(current) = self.read_current(&join(root, place))? else {
                    downgrade("unsupported", "binding_path");
                    return Ok(());
                };
                if &current.type_hash != type_hash {
                    downgrade("no_match", "binding_type");
                    return Ok(());
                }
                let editable = scalar(&current.ty) || apply::editable_paths(self.client, &base, &[&current.path])
                    .map_err(|error| self.restate_base(&base, error))?;
                if !editable || !scalar_leaves(&current.value) {
                    downgrade("unsupported", "value_type");
                }
                located.current = Some(current);
            }
            Owner::SharedAsset { asset, revision, member } => {
                let (object, root) = &object_binding;
                if let Some(objects) = self.bindings.named_spaces.get(&object.space) {
                    let binding = &objects[&object.index];
                    let Some(checks) = binding.shared_assets.get(asset).filter(|checks| !checks.is_empty()) else {
                        downgrade("unsupported", "no_owner_binding");
                        return Ok(());
                    };
                    for check in checks {
                        if !valid_path(&check.path) {
                            downgrade("unsupported", "binding_path");
                            return Ok(());
                        }
                        let Some(current) = self.read_current(&join(root, &check.path))? else {
                            downgrade("unsupported", "binding_path");
                            return Ok(());
                        };
                        if !same_value(&current.value, &check.value) {
                            downgrade("no_match", "owner_changed");
                            return Ok(());
                        }
                    }
                }
                let Some(binding) = self.bindings.materials.get(asset) else {
                    downgrade("unsupported", "no_material_binding");
                    return Ok(());
                };
                if !valid_path(&binding.path) || !valid_path(member) {
                    downgrade("unsupported", "binding_path");
                    return Ok(());
                }
                let Some((reply, raw)) = self.state(&binding.path)? else {
                    downgrade("unsupported", "binding_path");
                    return Ok(());
                };
                if &material_revision(&raw) != revision {
                    downgrade("no_match", "owner_changed");
                    return Ok(());
                }
                let Some(current) = self.read_current(&join(&binding.path, member))? else {
                    downgrade("unsupported", "binding_path");
                    return Ok(());
                };
                let editable = apply::editable_paths(self.client, &base, &[&binding.path, &current.path])
                    .map_err(|error| self.restate_base(&base, error))?;
                if !editable || !scalar_leaves(&current.value) || !scalar_leaves(&reply["value"]) {
                    downgrade("unsupported", "value_type");
                }
                located.material = Some(Material { path: binding.path.clone(), value: reply["value"].clone() });
                located.current = Some(current);
            }
            Owner::Producer { function } => {
                located.source = self.producer_source(&located.base, &function.name)?;
                if located.source.is_none() {
                    downgrade("no_match", "owner_changed");
                }
            }
        }
        Ok(())
    }

    /// The canonical declaration of a function, from the published navigation index of the base.
    fn producer_source(&mut self, base: &Base, name: &str) -> Result<Option<Value>, EditError> {
        let Some(resolved) = navigation_resolver::resolve(self.client, &self.index, base)? else {
            let actual = self.base()?;
            return Err(EditError::stale_base(base, &actual));
        };
        let index = &resolved.index;
        let Some(fact) = index.definitions().iter().find(|d| d.def.kind == DefKind::Function && d.def.name == name) else {
            return Ok(None);
        };
        let [start, end] = fact.span;
        let text = index.source().get(start as usize..end as usize).unwrap_or_default();
        Ok(Some(json!({"def": fact.def, "span": fact.span, "text": text})))
    }
}

/// The frame part of a locate, without a host: base, frame lookup and owner selection over the
/// renderer evidence. `current` is the serving frontend's coherent published base. The result has
/// the §8.8.2 shape with `current` and `source` unset, and makes no change.
pub fn select_frame(
    frames: &mut dyn FrameSource,
    request: &[u8],
    current: &Base,
    authorized: impl FnOnce(&str) -> bool,
) -> Result<Value, EditError> {
    let req = parse_request(request)?;
    if req.change.is_some() || req.guard.is_some() {
        return Err(bad_reason("locate_with_change").into());
    }
    if !authorized(&req.frame.window) {
        return Err(denied().into());
    }
    Ok(select_frame_pinned(frames, &req, current)?.json(&req))
}

fn select_frame_pinned(frames: &mut dyn FrameSource, req: &Request, current: &Base) -> Result<Located, EditError> {
    if current != &req.base {
        return Err(EditError::stale_base(&req.base, current));
    }
    let observed = match frames.lookup(&req.frame, &req.base) {
        Lookup::Unsupported => return Ok(Located::empty(&req.base, "unsupported_renderer")),
        Lookup::Missed => return Ok(Located::empty(&req.base, "frame_missed")),
        Lookup::Found(observed) => observed,
    };
    if observed.is_pixel() && req.select.at.is_none() {
        return Ok(Located::empty(&req.base, "unsupported"));
    }
    let mut located = match req.select.at {
        Some(at) => select_at(frames, &observed, req, at)?,
        None => select_filtered(&observed, req),
    };
    if located.status == "ok" {
        let owner = located.owner().cloned().expect("ok has an owner");
        let target = located.target.as_ref().and_then(|t| t.object.as_ref());
        located.affected = affected(&observed, &req.select.role, target, &owner);
        if req.scope.is_some_and(|scope| scope != Scope::of(&owner)) {
            located.status = "scope_mismatch";
        }
    }
    Ok(located)
}

fn denied() -> Refusal {
    Refusal { code: "E_NAVIGATION_DENIED", details: json!({}) }
}

fn sorted(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.sort_by_key(|c| c.json().to_string());
    candidates.dedup_by_key(|c| c.json().to_string());
    candidates.truncate(CANDIDATES_MAX);
    candidates
}

/// `at` is exactly the §8.8 `property_owners` query over the same frame source.
fn select_at(frames: &mut dyn FrameSource, observed: &ObservedFrame, req: &Request, at: Point) -> Result<Located, EditError> {
    let mut query = json!({"kind": "property_owners", "frame": req.frame, "at": at, "role": req.select.role});
    if let Some(object) = &req.select.object {
        query["object"] = json!(object);
    }
    let request = json!({"schema": navigation_index::SCHEMA, "base": req.base, "query": query, "limit": 64});
    let result = crate::window_scene::query_source(frames, &serde_json::to_vec(&request).expect("json"), &req.base, |_| true)?;
    let status = match result["status"].as_str() {
        Some("ok") => "ok",
        Some("ambiguous") => "ambiguous",
        Some("frame_missed") => "frame_missed",
        Some("unsupported_renderer") => "unsupported_renderer",
        _ => "no_match",
    };
    let draws = observed.draws_at(at);
    let candidate = |row: &Value| -> Option<Candidate> {
        let object: ObjectId = serde_json::from_value(row["object"].clone()).ok()?;
        let owner: Owner = serde_json::from_value(row["owner"].clone()).ok()?;
        let draw = draws.iter().find(|d| d.binding.as_ref().is_some_and(|b|
            b.object == object && b.role == req.select.role && b.owner.as_ref() == Some(&owner)))?;
        Some(Candidate { object: Some(object), owner: Some(owner), bounds: draw.bounds, rgba: draw.rgba })
    };
    let candidates: Vec<Candidate> = result["items"].as_array().into_iter().flatten().filter_map(candidate).collect();
    let mut located = Located::empty(&req.base, status);
    if status == "ok" {
        located.target = candidates.first().cloned();
    }
    located.candidates = sorted(candidates);
    Ok(located)
}


/// Role, color, region and object filters over the draws proven visible somewhere in the frame.
fn select_filtered(observed: &ObservedFrame, req: &Request) -> Located {
    let size = observed.size();
    let mut unknown = Vec::new();
    let mut objects: BTreeMap<ObjectId, (Candidate, BTreeSet<String>, bool)> = BTreeMap::new();
    for draw in observed.visible_draws() {
        let (Some(bounds), Some(rgba)) = (draw.bounds, draw.rgba) else {
            return Located::empty(&req.base, "unsupported");
        };
        let color_matches = req.select.color.is_none_or(|(rgb, alpha)|
            rgba[..3] == rgb && alpha.is_none_or(|a| rgba[3] == a));
        if !color_matches || !req.select.region.is_none_or(|r| r.contains(bounds, size)) {
            continue;
        }
        let Some(binding) = &draw.binding else {
            // An unattributed visible draw could be the requested object: the set is not proven.
            if req.select.object.is_none() {
                unknown.push(Candidate { object: None, owner: None, bounds: draw.bounds, rgba: draw.rgba });
            }
            continue;
        };
        if binding.role != req.select.role || req.select.object.as_ref().is_some_and(|o| o != &binding.object) {
            continue;
        }
        let entry = objects.entry(binding.object.clone()).or_insert_with(|| {
            (Candidate { object: Some(binding.object.clone()), owner: None, bounds: draw.bounds, rgba: draw.rgba }, BTreeSet::new(), false)
        });
        entry.0.bounds = Some(union(entry.0.bounds.expect("scene bounds"), bounds));
        entry.0.rgba = draw.rgba;
        match &binding.owner {
            Some(owner) => {
                entry.1.insert(serde_json::to_string(owner).expect("owner"));
                entry.0.owner = Some(owner.clone());
            }
            None => entry.2 = true,
        }
    }
    let mut rows: Vec<Candidate> = unknown.clone();
    for (candidate, owners, _) in objects.values() {
        if owners.len() <= 1 {
            rows.push(candidate.clone());
        } else {
            for owner in owners {
                let mut row = candidate.clone();
                row.owner = serde_json::from_str(owner).ok();
                rows.push(row);
            }
        }
    }
    let status = if !unknown.is_empty() || objects.len() > 1 {
        "ambiguous"
    } else if let Some((_, owners, unowned)) = objects.values().next() {
        match (owners.len(), unowned) {
            (1, false) => "ok",
            (0, _) => "no_match",
            _ => "ambiguous",
        }
    } else {
        "no_match"
    };
    let mut located = Located::empty(&req.base, status);
    if status == "ok" {
        located.target = objects.into_values().next().map(|(candidate, _, _)| candidate);
    }
    located.candidates = sorted(rows);
    located
}

/// The objects in the frame whose `role` binds `owner`: only the target for an instance.
fn affected(observed: &ObservedFrame, role: &str, target: Option<&ObjectId>, owner: &Owner) -> Vec<ObjectId> {
    if Scope::of(owner) == Scope::Instance {
        return target.into_iter().cloned().collect();
    }
    let objects: BTreeSet<ObjectId> = observed
        .visible_draws()
        .into_iter()
        .filter_map(|draw| draw.binding)
        .filter(|binding| binding.role == role && binding.owner.as_ref() == Some(owner))
        .map(|binding| binding.object)
        .collect();
    objects.into_iter().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn request_json_keeps_floats_and_rejects_duplicate_keys() {
        let value = json::parse(br#"{"value":[-0,0.125,1e-40]}"#).unwrap();
        assert!(value["value"][0].as_f64().unwrap().is_sign_negative());
        assert_eq!(value["value"][1].as_f64(), Some(0.125));
        assert!(json::parse(br#"{"value":{"x":0.1,"\u0078":0.2}}"#).is_none());
        assert!(json::parse(br#"{"value":[1.0,]}"#).is_none());
        let deep = format!("{}0.5{}", "[".repeat(150), "]".repeat(150));
        assert!(json::parse(deep.as_bytes()).is_some());
    }

    use super::*;

    #[test]
    fn named_roots_and_exact_zero_guards() {
        let base = Base { target: "t".into(), generation: 7, ir_hash: String::new(), commit_id: None };
        let mut object = ObjectId { space: "world".into(), index: 2, generation: 7 };
        let mut bindings = StateBindings::default();
        bindings.named_spaces.entry("world".into()).or_default().insert(2, NamedObjectBinding {
            root: "world.car".into(), shared_assets: BTreeMap::new(), producer_roles: BTreeMap::new(),
        });
        assert_eq!(object_root(&bindings, &object, &base), Ok(("world.car".into(), None)));
        object.generation = 8;
        assert_eq!(object_root(&bindings, &object, &base), Err("object_not_live"));
        bindings.spaces.insert("world".into(), SpaceBinding { root: "cars".into(), lifetime: "gen".into() });
        assert_eq!(object_root(&bindings, &object, &base), Err("binding_path"));
        assert!(scalar_leaves(&json!({"some": [null, 1.5, true]})));
        assert!(!scalar_leaves(&json!({"enum": "Trunk"})));
        assert!(!same_value(&json!({"some": [-0.0]}), &json!({"some": [0.0]})));
    }

    #[test]
    fn paths_are_place_syntax_only() {
        for good in ["tint", "parts[3].tint", "a.b[0][12].c", "_x"] {
            assert!(valid_path(good), "{good}");
        }
        for bad in ["", "3a", "a..b", "a[01]", "a[]", "a.b;", "a b", "state.x = 1", "a[1", ".a", "a."] {
            assert!(!valid_path(bad), "{bad}");
        }
    }

    #[test]
    fn named_halves_include_the_middle_line() {
        let size = [8, 4];
        let at = |x, width| Bounds { x, y: 0, width, height: 1 };
        assert!(Region::Left.contains(at(0, 4), size) && !Region::Right.contains(at(0, 3), size));
        assert!(Region::Left.contains(at(2, 4), size) && Region::Right.contains(at(2, 4), size));
        assert!(Region::Right.contains(at(4, 4), size) && !Region::Left.contains(at(5, 2), size));
    }

    #[test]
    fn requests_reject_unknown_fields_and_mixed_selectors() {
        let base = json!({"target": "t1", "generation": 1, "ir_hash": "a".repeat(64), "commit_id": null});
        let request = |select: Value| {
            serde_json::to_vec(&json!({"schema": SCHEMA, "base": base, "frame": {"window": "w", "present": 1}, "select": select})).unwrap()
        };
        assert!(parse_request(&request(json!({"role": "fill_color", "region": "left"}))).is_ok());
        assert!(parse_request(&request(json!({"role": "fill_color", "color": "#0a0B0c"}))).is_ok());
        for bad in [
            json!({"role": "fill_color", "at": {"x": 1, "y": 1}, "region": "left"}),
            json!({"role": "fill_color", "region": "middle"}),
            json!({"role": "fill_color", "color": "#12345"}),
            json!({"role": "fill_color", "region": {"x": 0, "y": 0, "width": 0, "height": 1}}),
            json!({"role": "fill color"}),
            json!({"role": "fill_color", "extra": 1}),
        ] {
            assert_eq!(parse_request(&request(bad.clone())).unwrap_err().code, "E_BAD_REQUEST", "{bad}");
        }
        let duplicate = br#"{"schema":"zorn.observation-edit/v1","schema":"x"}"#;
        assert_eq!(parse_request(duplicate).unwrap_err().code, "E_BAD_REQUEST");
    }
}
