use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::navigation_index::{
    Base, DefKind, REQUEST_LIMIT, RESULT_LIMIT, Refusal, SCHEMA, U32_MAX, bad_reason, bad_request,
    fields, opaque_id, page, page_bound, parse_base,
};

use super::{
    Binding, Bounds, EVIDENCE_MAX, Evidence, FrameId, FrameSource, FrameView, Lookup, ObjectId,
    Owner, Point,
};

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Bindings come from the trusted renderer, which checks the type and resolves
/// the place under the captured schema. Reject malformed or unbounded evidence.
pub(super) fn valid_binding(binding: &Binding) -> bool {
    binding.object.generation != 0
        && valid_id(&binding.object.space)
        && valid_id(&binding.role)
        && match &binding.owner {
            None => true,
            Some(Owner::Instance {
                field,
                place,
                type_hash,
            }) => {
                field.kind == DefKind::Field
                    && !field.name.is_empty()
                    && field.name.len() <= EVIDENCE_MAX
                    && !place.is_empty()
                    && place.len() <= EVIDENCE_MAX
                    && hash(type_hash)
            }
            Some(Owner::Producer { function }) => {
                function.kind == DefKind::Function
                    && !function.name.is_empty()
                    && function.name.len() <= EVIDENCE_MAX
            }
            Some(Owner::SharedAsset {
                asset,
                member,
                revision,
            }) => valid_id(asset) && valid_id(member) && hash(revision),
        }
}

pub(super) fn encode_evidence(evidence: &Evidence) -> Option<Vec<u8>> {
    if !valid_base(&evidence.base) {
        return None;
    }
    bounded_json(evidence)
}

fn valid_base(base: &Base) -> bool {
    valid_id(&base.target) && hash(&base.ir_hash)
}

pub(super) fn valid_pixel_metadata(base: &Base, bindings: &[Option<Vec<Binding>>]) -> bool {
    valid_base(base)
        && bindings.iter().flatten().map(Vec::len).sum::<usize>() <= super::DRAWABLES_MAX
        && bindings.iter().flatten().all(|group| {
            !group.is_empty()
                && group.iter().all(|binding| binding.object == group[0].object && valid_binding(binding))
        })
        && bounded_json(&(base, bindings)).is_some()
}

fn bounded_json(value: &impl serde::Serialize) -> Option<Vec<u8>> {
    // Stop serializing when the whole observation would exceed the budget.
    struct Budget(Vec<u8>);
    impl std::io::Write for Budget {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if data.len() > EVIDENCE_MAX - self.0.len() {
                return Err(std::io::Error::other(
                    "presentation evidence exceeds the byte limit",
                ));
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut budget = Budget(Vec::new());
    serde_json::to_writer(&mut budget, value).ok()?;
    Some(budget.0)
}

fn denied() -> Refusal {
    Refusal {
        code: "E_NAVIGATION_DENIED",
        details: json!({}),
    }
}

fn object_id(value: &Value) -> Result<ObjectId, Refusal> {
    let identity = fields(value, &["space", "index", "gen"], &[])?;
    Ok(ObjectId {
        space: opaque_id(&identity["space"]).ok_or_else(bad_request)?,
        index: u32::try_from(identity["index"].as_u64().ok_or_else(bad_request)?)
            .map_err(|_| bad_request())?,
        generation: identity["gen"]
            .as_u64()
            .filter(|&generation| generation != 0)
            .ok_or_else(bad_request)?,
    })
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, Refusal> {
    serde_json::from_value(value.clone()).map_err(|_| bad_request())
}

/// Proven visible geometry available to the trusted observation adapter. The
/// public §8.8 list results use the roles and owners without geometry fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleDrawable {
    pub bounds: Bounds,
    pub binding: Binding,
}

impl FrameView {
    /// Return the clipped drawable bounds for proven semantic contributors at this pixel.
    /// The caller holds the trusted view and supplies its authorization for the window.
    pub fn visible_drawables(
        &mut self,
        current: &Base,
        frame: &FrameId,
        at: Point,
        authorized: impl FnOnce(&str) -> bool,
    ) -> Result<Option<Vec<VisibleDrawable>>, Refusal> {
        if !authorized(&frame.window) {
            return Err(denied());
        }
        let Some((size, evidence)) = self.frame_evidence(frame, current) else {
            return Ok(None);
        };
        Ok(Some(
            evidence
                .visible(size, Some(at))
                .into_iter()
                .filter_map(|draw| {
                    Some(VisibleDrawable {
                        bounds: draw.bounds,
                        binding: draw.binding.clone()?,
                    })
                })
                .collect(),
        ))
    }

    pub(super) fn frame_evidence(&mut self, frame: &FrameId, base: &Base) -> Option<([u32; 2], Evidence)> {
        if frame.window != self.window || frame.present == 0 {
            return None;
        }
        let (presented, evidence) = self.read(frame.present)?;
        let evidence = evidence.filter(|evidence| &evidence.base == base)?;
        Some((presented.framebuffer, evidence))
    }

    /// Serve one read-only §8.8 request. The serving frontend supplies the current coherent
    /// published base and checks its view scope using `authorized`. Neither the socket nor
    /// host state is exposed to the requester.
    pub fn query(
        &mut self,
        request: &[u8],
        current: &Base,
        authorized: impl FnOnce(&str) -> bool,
    ) -> Result<Value, Refusal> {
        serve(self, request, current, authorized)
    }
}

/// Serve one read-only §8.8 visual request from any retained frame source.
pub(super) fn serve(
    source: &mut dyn FrameSource,
    request: &[u8],
    current: &Base,
    authorized: impl FnOnce(&str) -> bool,
) -> Result<Value, Refusal> {
        if request.len() > REQUEST_LIMIT {
            return Err(bad_request());
        }
        let request = zorn_ir::parse_json(request).map_err(|_| bad_request())?;
        let req = fields(&request, &["schema", "base", "query"], &["offset", "limit"])?;
        if req["schema"].as_str() != Some(SCHEMA) {
            return Err(bad_request());
        }
        let selection = &req["query"];
        let property = match selection.get("kind").and_then(Value::as_str) {
            Some("property_owners") => true,
            Some("visible_objects") => false,
            _ => return Err(bad_request()),
        };
        let query = if property {
            fields(selection, &["kind", "frame", "role", "at"], &["object"])?
        } else {
            fields(selection, &["kind", "frame"], &["at"])?
        };
        let frame: FrameId = decode(&query["frame"])?;
        if !valid_id(&frame.window) {
            return Err(bad_request());
        }
        if !authorized(&frame.window) {
            return Err(denied());
        }

        let base = parse_base(&req["base"])?;
        let offset = page_bound(req.get("offset"), 0..=U32_MAX, 0)?;
        let limit = page_bound(req.get("limit"), 1..=64, 16)?;
        let at: Option<Point> = query.get("at").map(decode).transpose()?;
        let role = query
            .get("role")
            .map(|value| opaque_id(value).ok_or_else(bad_request))
            .transpose()?;
        let selected = query.get("object").map(object_id).transpose()?;
        if base != *current {
            return Err(Refusal {
                code: "E_NAVIGATION_STALE_BASE",
                details: json!({"expected": base, "actual": current}),
            });
        }
        let empty = |status| page(&base, status, Vec::new(), offset, limit);
        let observed = match source.lookup(&frame, &base) {
            Lookup::Unsupported => return empty("unsupported_renderer"),
            Lookup::Missed => return empty("frame_missed"),
            Lookup::Found(observed) if observed.base() == &base => observed,
            Lookup::Found(_) => return empty("frame_missed"),
        };
        if at.is_some_and(|p| p.x >= observed.size()[0] || p.y >= observed.size()[1]) {
            return empty("no_match");
        }

        let visible = observed.visible_bindings(at);
        let mut objects = BTreeMap::<&ObjectId, BTreeSet<&str>>::new();
        let mut owners = BTreeMap::new();
        let mut unmapped = false;
        let mut unowned = false;
        for binding in visible {
            let Some(binding) = binding else {
                unmapped = true;
                continue;
            };
            objects
                .entry(&binding.object)
                .or_default()
                .insert(&binding.role);
            if role.as_ref() == Some(&binding.role)
                && selected.as_ref().is_none_or(|id| id == &binding.object)
            {
                if let Some(owner) = &binding.owner {
                    let row = json!({"object": binding.object, "owner": owner});
                    owners.insert(row.to_string(), row);
                } else {
                    unowned = true;
                }
            }
        }
        let pixel_unmapped = observed.is_pixel() && unmapped;
        let overlap = at.is_some() && (objects.len() > 1 || (unmapped && !objects.is_empty()));
        let rows: Vec<Value>;
        let ambiguous;
        if property {
            rows = owners.into_values().collect();
            ambiguous = pixel_unmapped || (observed.is_pixel() && unowned && !rows.is_empty())
                || (selected.is_none() && overlap) || rows.len() > 1;
        } else {
            let mut rows_by_json = BTreeMap::new();
            for (object, roles) in objects {
                let row = json!({"object": object, "roles": roles});
                rows_by_json.insert(row.to_string(), row);
            }
            rows = rows_by_json.into_values().collect();
            ambiguous = pixel_unmapped || overlap;
        }
        let status = if ambiguous {
            "ambiguous"
        } else if rows.is_empty() {
            "no_match"
        } else {
            "ok"
        };
        let mut result = page(&base, status, rows, offset, limit)?;
        if property
            && status == "ok"
            && let Some(row) = result["items"].get(0)
        {
            result["guard"] = json!({
                "base": base, "selection": selection, "object": row["object"], "owner": row["owner"],
            });
        }
        if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > RESULT_LIMIT) {
            return Err(bad_reason("result_limit"));
        }
        Ok(result)
}
