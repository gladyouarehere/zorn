use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{json, Map, Value};
use zorn_ir::{Manifest, ManifestType};

use crate::output::{Failure, EXIT_REFUSED};
use super::journal::Anchor;

// Offline inspection has no domain quota; cap both file and expanded JSON work.
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_VALUES: usize = 1_000_000;
const MAX_DEPTH: usize = 128;
const NIL: u32 = u32::MAX;

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(EXIT_REFUSED, "E_CHECKPOINT_INVALID", message, json!({}))
}
fn exhausted() -> Failure {
    Failure::new(EXIT_REFUSED, "E_OOM", "checkpoint exceeds offline inspection resource limit", json!({}))
}


fn target_error() -> Failure {
    Failure::new(EXIT_REFUSED, "E_CHECKPOINT_TARGET", "checkpoint target does not match the manifest or host", json!({}))
}

pub(super) fn state(dir: &Path, a: &Anchor, m: &Manifest) -> Result<Value, Failure> {
    let path = dir.join("checkpoints").join(format!("{}.zornstate", a.seq));
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path).map_err(|e| Failure::io(&path, "open checkpoint", &e))?;
    let metadata = file.metadata().map_err(|e| Failure::io(&path, "stat checkpoint", &e))?;
    if !metadata.is_file() || metadata.len() != a.bytes { return Err(invalid("checkpoint file or size does not match journal")); }
    if a.bytes > MAX_FILE { return Err(exhausted()); }
    let mut bytes = Vec::new();
    file.take(a.bytes + 1).read_to_end(&mut bytes).map_err(|e| Failure::io(&path, "read checkpoint", &e))?;
    if bytes.len() as u64 != a.bytes { return Err(invalid("checkpoint size does not match journal")); }
    decode(&bytes, a, m)
}

fn decode(bytes: &[u8], a: &Anchor, m: &Manifest) -> Result<Value, Failure> {
    let mut r = Reader { data: bytes, pos: 0, values: 0 };
    if r.take(8)? != b"ZRSTATE1" { return Err(invalid("invalid checkpoint magic")); }
    let n = r.number(2)? as usize;
    let target = r.take(n)?;
    let commit = r.number(8)?;
    let generation = r.number(8)?;
    let tick = r.number(8)?;
    let ir = r.take(64)?;
    let state_hash = r.take(64)?;
    let payload_len = r.number(8)?;
    let start = r.pos;
    let remaining = bytes.len().checked_sub(start).ok_or_else(|| invalid("truncated header"))?;
    if remaining < 4 || payload_len != (remaining - 4) as u64 { return Err(invalid("checkpoint payload length does not match file")); }
    let end = bytes.len() - 4;
    let expected = u32::from_le_bytes(bytes[end..].try_into().unwrap());
    if crc32(&bytes[..end]) != expected { return Err(invalid("checkpoint CRC mismatch")); }
    let mt = m.target.as_ref().ok_or_else(target_error)?;
    if target != mt.triple.as_bytes() || !cfg!(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu", target_endian = "little", target_pointer_width = "64")) || mt.triple != "x86_64-unknown-linux-gnu" {
        return Err(target_error());
    }
    if commit != a.commit || generation != a.generation || tick != a.tick || ir != m.ir_hash.as_bytes() || state_hash != m.state_type_hash.as_bytes() {
        return Err(invalid("checkpoint anchor does not match journal and manifest"));
    }
    let mut names = HashMap::new();
    for ty in m.types.values() {
        if names.insert(ty.name.as_str(), ty).is_some() { return Err(invalid("duplicate manifest type name")); }
    }
    let root = m.types.get(&m.state_type_hash).ok_or_else(|| invalid("missing state type"))?;
    let mut payload = Reader { data: &bytes[start..end], pos: 0, values: 0 };
    let value = payload.value(root, &names, 0)?;
    if payload.pos != payload.data.len() { return Err(invalid("checkpoint payload has trailing bytes")); }
    Ok(value)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 { crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1)); }
    }
    !crc
}

struct Reader<'a> { data: &'a [u8], pos: usize, values: usize }
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Failure> {
        let end = self.pos.checked_add(n).filter(|&end| end <= self.data.len()).ok_or_else(|| invalid("truncated checkpoint"))?;
        let result = &self.data[self.pos..end];
        self.pos = end;
        Ok(result)
    }
    fn number(&mut self, n: usize) -> Result<u64, Failure> {
        let mut b = [0; 8];
        b[..n].copy_from_slice(self.take(n)?);
        Ok(u64::from_le_bytes(b))
    }
    fn elem<'b>(ty: &ManifestType, names: &HashMap<&str, &'b ManifestType>) -> Result<&'b ManifestType, Failure> {
        ty.elem.as_deref().and_then(|name| names.get(name)).copied().ok_or_else(|| invalid("missing element type"))
    }
    fn value(&mut self, ty: &ManifestType, names: &HashMap<&str, &ManifestType>, depth: usize) -> Result<Value, Failure> {
        self.values += 1;
        if depth > MAX_DEPTH || self.values > MAX_VALUES { return Err(exhausted()); }
        let child = depth + 1;
        Ok(match ty.kind.as_str() {
            "primitive" => match ty.name.as_str() {
                "bool" => match self.number(1)? { 0 => json!(false), 1 => json!(true), _ => return Err(invalid("invalid bool")) },
                "u8" => json!(self.number(1)?), "u16" => json!(self.number(2)?), "u32" => json!(self.number(4)?),
                "u64" | "usize" => json!(self.number(8)?),
                "i8" => json!(self.number(1)? as u8 as i8), "i16" => json!(self.number(2)? as u16 as i16),
                "i32" => json!(self.number(4)? as u32 as i32), "i64" => json!(self.number(8)? as i64),
                "f32" => json!({"bits": format!("{:08x}", self.number(4)?)}),
                "f64" => json!({"bits": format!("{:016x}", self.number(8)?)}),
                _ => return Err(invalid("unknown primitive type")),
            },
            "struct" => {
                let mut out = Map::new();
                for field in &ty.fields {
                    let t = names.get(field.ty.as_str()).ok_or_else(|| invalid("missing field type"))?;
                    if out.insert(field.name.clone(), self.value(t, names, child)?).is_some() { return Err(invalid("duplicate field name")); }
                }
                Value::Object(out)
            },
            "enum" | "payload_enum" => {
                let tag = self.number(4)? as usize;
                let variant = ty.variants.get(tag).ok_or_else(|| invalid("invalid enum discriminant"))?;
                if ty.kind == "payload_enum" {
                    if let Some(field) = ty.fields.iter().find(|f| f.name == *variant) {
                        let t = names.get(field.ty.as_str()).ok_or_else(|| invalid("missing variant type"))?;
                        let mut out = Map::new();
                        out.insert(variant.clone(), self.value(t, names, child)?);
                        Value::Object(out)
                    } else { json!(variant) }
                } else { json!(variant) }
            },
            "option" => match self.number(1)? {
                0 => Value::Null,
                1 => json!({"some": self.value(Self::elem(ty, names)?, names, child)?}),
                _ => return Err(invalid("invalid option tag")),
            },
            "handle" => json!({"index": self.number(4)?, "gen": self.number(4)?}),
            "array" | "seq" => {
                let count = if ty.kind == "array" { ty.count.ok_or_else(|| invalid("missing array count"))? } else { self.number(4)? as u32 };
                if count as usize > MAX_VALUES.saturating_sub(self.values) { return Err(exhausted()); }
                let elem = Self::elem(ty, names)?;
                let mut out = Vec::new();
                for _ in 0..count { out.push(self.value(elem, names, child)?); }
                Value::Array(out)
            },
            "bytes" | "string" => {
                let len = self.number(4)? as usize;
                let bytes = self.take(len)?;
                if ty.kind == "string" {
                    let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid UTF-8 string"))?;
                    json!({"chars": text.chars().count(), "text": text})
                } else {
                    use std::fmt::Write;
                    let mut hex = String::with_capacity(len * 2);
                    for byte in bytes { write!(hex, "{byte:02x}").unwrap(); }
                    json!({"len": len, "hex": hex})
                }
            },
            "arena" => {
                let high = self.number(4)? as u32;
                let free_head = self.number(4)? as u32;
                if high == NIL || high as usize > (self.data.len() - self.pos) / 4 {
                    return Err(invalid("invalid arena high watermark"));
                }
                if high as usize > MAX_VALUES.saturating_sub(self.values) { return Err(exhausted()); }
                self.values += high as usize;
                let elem = Self::elem(ty, names)?;
                let mut slots = Vec::new();
                let mut links = Vec::new();
                let mut reusable = 0usize;
                for _ in 0..high {
                    let generation = self.number(4)? as u32;
                    if generation == 0 || generation == NIL { return Err(invalid("invalid arena generation")); }
                    if generation & 1 != 0 {
                        slots.push(json!({"gen": generation, "value": self.value(elem, names, child)?}));
                        links.push(None);
                    } else if generation == NIL - 1 {
                        slots.push(json!({"gen": generation}));
                        links.push(None);
                    } else {
                        let next = self.number(4)? as u32;
                        slots.push(json!({"gen": generation, "next": next}));
                        links.push(Some(next));
                        reusable += 1;
                    }
                }
                let mut next = free_head;
                let mut seen = 0;
                while next != NIL {
                    if seen >= reusable { return Err(invalid("invalid arena free list")); }
                    next = links.get(next as usize).and_then(|v| *v).ok_or_else(|| invalid("invalid arena free list"))?;
                    seen += 1;
                }
                if seen != reusable { return Err(invalid("arena free list omits slots")); }
                json!({"free_head": free_head, "slots": slots})
            },
            _ => return Err(invalid("unknown manifest type kind")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(name: &str, kind: &str, elem: Option<&str>) -> ManifestType {
        ManifestType {
            name: name.into(), kind: kind.into(), copy: true, size: 8, align: 8,
            doc: None, fields: vec![], variants: vec![], elem: elem.map(str::to_owned),
            count: None, payload_offset: None,
        }
    }

    fn manifest(root: ManifestType, extra: Vec<ManifestType>) -> Manifest {
        let hash = "2".repeat(64);
        let mut types = std::collections::BTreeMap::new();
        types.insert(hash.clone(), root.clone());
        for (i, t) in extra.into_iter().enumerate() { types.insert(format!("{i:064x}"), t); }
        Manifest {
            abi_version: 1, compiler_version: String::new(),
            target: Some(zorn_ir::ManifestTarget { triple: "x86_64-unknown-linux-gnu".into(), pointer_width: 64, endian: "little".into() }),
            cell_name: String::new(), ir_hash: "1".repeat(64), base_ir_hash: None,
            bundle_hash: None, binary: None, state_type: root.name, state_type_hash: hash,
            state_size: 8, state_align: 8, caps: vec![], imports: vec![], types,
            functions: Default::default(), invariants: vec![], trap_site_count: Some(0),
            migration: None, build: None,
        }
    }

    fn checkpoint(payload: &[u8], m: &Manifest) -> (Vec<u8>, Anchor) {
        let mut b = b"ZRSTATE1".to_vec();
        let target = m.target.as_ref().unwrap().triple.as_bytes();
        b.extend_from_slice(&(target.len() as u16).to_le_bytes());
        b.extend_from_slice(target);
        for v in [1u64, 2, 3] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(m.ir_hash.as_bytes());
        b.extend_from_slice(m.state_type_hash.as_bytes());
        b.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        b.extend_from_slice(payload);
        b.extend_from_slice(&crc32(&b).to_le_bytes());
        let anchor = Anchor { seq: 4, commit: 1, generation: 2, tick: 3, bytes: b.len() as u64 };
        (b, anchor)
    }

    #[test]
    fn header_crc_and_exact_payload_are_checked() {
        let m = manifest(ty("bool", "primitive", None), vec![]);
        let (b, a) = checkpoint(&[1], &m);
        assert_eq!(decode(&b, &a, &m).unwrap(), json!(true));
        let mut bad = b.clone();
        bad[0] ^= 1;
        assert!(decode(&bad, &a, &m).is_err());
        let mut bad = b.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(decode(&bad, &a, &m).is_err());
        let (bad, a) = checkpoint(&[1, 0], &m);
        assert!(decode(&bad, &a, &m).is_err());
        let (bad, a) = checkpoint(&[2], &m);
        assert!(decode(&bad, &a, &m).is_err());
        let mut bad = b.clone();
        bad.push(0);
        assert!(decode(&bad, &a, &m).is_err());
    }

    #[test]
    fn arena_preserves_and_validates_free_list() {
        let m = manifest(ty("Arena<u16>", "arena", Some("u16")), vec![ty("u16", "primitive", None)]);
        let mut payload = Vec::new();
        for v in [3u32, 2, 2, NIL, 3] { payload.extend_from_slice(&v.to_le_bytes()); }
        payload.extend_from_slice(&0x1234u16.to_le_bytes());
        payload.extend_from_slice(&4u32.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
        let (b, a) = checkpoint(&payload, &m);
        assert_eq!(decode(&b, &a, &m).unwrap(), json!({
            "free_head": 2, "slots": [{"gen": 2, "next": NIL}, {"gen": 3, "value": 4660}, {"gen": 4, "next": 0}]
        }));
        for link in [2u32, 1, 3, NIL] {
            let mut bad = payload.clone();
            let n = bad.len();
            bad[n-4..].copy_from_slice(&link.to_le_bytes());
            let (b, a) = checkpoint(&bad, &m);
            assert!(decode(&b, &a, &m).is_err());
        }
    }

    #[test]
    fn float_bits_and_variable_values_are_lossless() {
        let m = manifest(ty("f32", "primitive", None), vec![]);
        for bits in [0x80000000u32, 0x7fc01234] {
            let (b, a) = checkpoint(&bits.to_le_bytes(), &m);
            assert_eq!(decode(&b, &a, &m).unwrap(), json!({"bits": format!("{bits:08x}")}));
        }
        let m = manifest(ty("String", "string", None), vec![]);
        let (b, a) = checkpoint(&[1, 0, 0, 0, 0xff], &m);
        assert!(decode(&b, &a, &m).is_err());
        let m = manifest(ty("Seq<bool>", "seq", Some("bool")), vec![ty("bool", "primitive", None)]);
        let (b, a) = checkpoint(&u32::MAX.to_le_bytes(), &m);
        assert!(decode(&b, &a, &m).is_err());
    }
}
