//! Observation-guided edits (DESIGN.md §8.8.2, A92) against a real host.
//!
//! The test plays the trusted frontend: it renders the live state of a small scene into
//! recorded frames with semantic bindings, and resolves requests such as "the left red sprite's
//! fill" through `zorn_cli::observation_edit` to exactly one typed owner. Every edit goes through the
//! verified `exec` or `patch` path with the pinned base. The scene has two lookalike sprites using
//! one shared material, a third sprite using a second material with identical values, and a glow
//! produced by the function `shade`.
//!
//! Hosts are found like every other live CLI test: `$ZORN_HOST`, else
//! `runtime/build/zorn-host` (`make -C runtime`). While the host's profile is not admitted
//! (`E_TARGET_UNSUPPORTED`) the live tests are skipped with a note.

#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use zorn_cli::client::Client;
use zorn_cli::navigation_index::{Base, Def, DefKind};
use zorn_cli::navigation_resolver;
use zorn_cli::observation_edit::{EditError, FrameGate, MaterialBinding, NamedObjectBinding, OwnerCheck, Session, SpaceBinding, StateBindings, material_revision, SCHEMA};
use zorn_cli::window_scene::{Binding, Bounds, Drawable, FrameId, FrameSource, Lookup, ObjectId, Owner, RecordedFrames};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_zorn");
const SIZE: [u32; 2] = [16, 4];

const SCENE: &str = r#"struct Piece {
    gen: u64,
    tint: u8,
    material: usize,
    x: u32,
}

struct Material {
    fill: u8,
    shine: u8,
}

struct Scene {
    pieces: [Piece; 3],
    materials: [Material; 2],
    glow: u8,
}

cell scene {
    state: Scene;
}

fn shade(tint: u8) -> u8 {
    return tint;
}

fn scene.init() -> Scene {
    return Scene {
        pieces: [
            Piece { gen: 1, tint: 10, material: 0, x: 0 },
            Piece { gen: 2, tint: 10, material: 0, x: 10 },
            Piece { gen: 3, tint: 30, material: 1, x: 4 },
        ],
        materials: [Material { fill: 100, shine: 1 }, Material { fill: 100, shine: 1 }],
        glow: 0,
    };
}

fn scene.step(inout s: Scene, _dt: f64) -> void {
    s.glow = shade(s.pieces[0].tint);
}
"#;

// ---- Harness ------------------------------------------------------------------------------

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A private runtime directory, navigation store and scene file. Hosts started in it are killed
/// and the directory is removed on drop.
struct Tmp {
    dir: PathBuf,
}

impl Tmp {
    fn new(tag: &str) -> Tmp {
        // Socket paths must stay below UNIX_PATH_MAX (108 bytes).
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 40 { PathBuf::from("/tmp") } else { base };
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("aloe-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rt")).unwrap();
        std::fs::set_permissions(dir.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.join("scene.zorn"), SCENE).unwrap();
        Tmp { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn cli(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = Command::new(BIN)
            .arg("--json")
            .args(args)
            .env("ZORN_RUNTIME_DIR", self.dir.join("rt"))
            .env("XDG_CACHE_HOME", self.dir.join("xdg"))
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let v = serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{args:?}: not JSON ({e}): {text}"));
        (out.status.code(), v)
    }

    /// Starts the scene detached. `None` when the host's profile is not admitted.
    fn start(&self) -> Option<(PathBuf, FrameGate)> {
        let file = self.path("scene.zorn");
        let mut command = Command::new(BIN);
        command.arg("--json").args(["run", file.to_str().unwrap(), "--detach"])
            .env("ZORN_RUNTIME_DIR", self.dir.join("rt"))
            .env("XDG_CACHE_HOME", self.dir.join("xdg"))
            .current_dir(&self.dir).stdin(Stdio::null());
        let (gate, host_endpoint) = FrameGate::channel(&mut command).unwrap();
        let out = command.output().unwrap();
        drop(host_endpoint);
        let code = out.status.code();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        if v["ok"] == json!(true) {
            return Some((PathBuf::from(v["result"]["socket"].as_str().unwrap()), gate));
        }
        assert_ne!(v["error"]["code"], "E_HOST_NOT_FOUND", "build the host first (make -C runtime) or set $ZORN_HOST: {v}");
        assert_eq!((code, v["error"]["code"].as_str()), (Some(4), Some("E_TARGET_UNSUPPORTED")), "{v}");
        eprintln!("skipped: the zorn-host profile is not admitted (E_TARGET_UNSUPPORTED)");
        None
    }

    fn pids(&self) -> Vec<i32> {
        let Ok(entries) = std::fs::read_dir(self.dir.join("rt")) else { return Vec::new() };
        entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".json")?.rsplit_once('-')?.1.parse().ok())
            .collect()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        for pid in self.pids() {
            // SAFETY: plain kill(2) on a pid recorded by a host this test started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The frontend: its own application connection, its renderer and its bindings.
struct Frontend {
    socket: PathBuf,
    app: Client,
    gate: FrameGate,
    target: String,
    frames: RecordedFrames,
    bindings: StateBindings,
    store: PathBuf,
    u8_hash: String,
}

fn state(client: &mut Client, path: &str) -> (Value, String) {
    let (reply, raw) = client.call_keeping("state", json!({"path": path}), "value").unwrap();
    (reply, raw.map(|r| r.get().to_string()).unwrap_or_default())
}

impl Frontend {
    fn new(t: &Tmp, socket: PathBuf, gate: FrameGate, opted_in: bool) -> Frontend {
        let mut app = Client::connect(&socket).unwrap();
        let target = navigation_resolver::target_id(&app).unwrap();
        let u8_hash = state(&mut app, "pieces[0].tint").0["type_hash"].as_str().unwrap().to_string();
        let mut bindings = StateBindings::default();
        bindings.spaces.insert("pieces".into(), SpaceBinding { root: "pieces".into(), lifetime: "gen".into() });
        bindings.named_spaces.entry("fx".into()).or_default().insert(0, NamedObjectBinding {
            root: "glow".into(),
            shared_assets: Default::default(),
            producer_roles: [("glow_color".into(), Def { kind: DefKind::Function, name: "shade".into() })].into_iter().collect(),
        });
        for m in 0..2 {
            bindings.materials.insert(format!("mat-{m}"), MaterialBinding { path: format!("materials[{m}]") });
        }
        Frontend {
            socket,
            app,
            gate,
            target,
            frames: RecordedFrames::new("play-1", opted_in).unwrap(),
            bindings,
            store: t.path("nav"),
            u8_hash,
        }
    }

    fn base(&mut self) -> Base {
        navigation_resolver::observe(&mut self.app, &self.target).unwrap()
    }

    /// Draw the live scene and record the presentation under the current published base.
    fn render_with(&mut self, extra: &[Drawable]) -> (Base, FrameId) {
        let base = self.base();
        let scene = state(&mut self.app, "").0["value"].clone();
        let mut draws = Vec::new();
        for (i, piece) in scene["pieces"].as_array().unwrap().iter().enumerate() {
            let generation = piece["gen"].as_u64().unwrap();
            if generation == 0 {
                continue;
            }
            let object = ObjectId { space: "pieces".into(), index: i as u32, generation };
            let x = piece["x"].as_u64().unwrap() as u32;
            let m = piece["material"].as_u64().unwrap();
            let (material, raw) = state(&mut self.app, &format!("materials[{m}]"));
            let fill = material["value"]["fill"].as_u64().unwrap() as u8;
            draws.push(Drawable {
                bounds: Bounds { x, y: 0, width: 2, height: 2 },
                rgba: [piece["tint"].as_u64().unwrap() as u8, 0, 0, 255],
                binding: Some(Binding {
                    object: object.clone(),
                    role: "fill_color".into(),
                    owner: Some(Owner::Instance {
                        field: Def { kind: DefKind::Field, name: "Piece.tint".into() },
                        place: "tint".into(),
                        type_hash: self.u8_hash.clone(),
                    }),
                }),
            });
            draws.push(Drawable {
                bounds: Bounds { x, y: 2, width: 2, height: 2 },
                rgba: [0, fill, 0, 255],
                binding: Some(Binding {
                    object,
                    role: "trim_color".into(),
                    owner: Some(Owner::SharedAsset {
                        asset: format!("mat-{m}"),
                        revision: material_revision(&raw),
                        member: "fill".into(),
                    }),
                }),
            });
        }
        draws.push(Drawable {
            bounds: Bounds { x: 14, y: 0, width: 2, height: 4 },
            rgba: [0, 0, scene["glow"].as_u64().unwrap() as u8, 255],
            binding: Some(Binding {
                object: ObjectId { space: "fx".into(), index: 0, generation: base.generation },
                role: "glow_color".into(),
                owner: Some(Owner::Producer { function: Def { kind: DefKind::Function, name: "shade".into() } }),
            }),
        });
        draws.extend_from_slice(extra);
        let frame = self.frames.present(SIZE, [0, 0, 0], &draws, Some(&base)).unwrap();
        (base, frame)
    }

    fn render(&mut self) -> (Base, FrameId) {
        self.render_with(&[])
    }

    fn session<R>(&mut self, f: impl FnOnce(&mut Session, &mut RecordedFrames, &mut FrameGate) -> R) -> R {
        let mut client = Client::connect(&self.socket).unwrap();
        let mut session = Session::new(&mut client, &self.bindings, Some(self.store.clone())).unwrap();
        assert_eq!(session.target(), self.target, "one host incarnation");
        f(&mut session, &mut self.frames, &mut self.gate)
    }

    fn locate(&mut self, request: &Value) -> Value {
        let bytes = serde_json::to_vec(request).unwrap();
        let result = self.session(|s, frames, _| s.locate(frames, &bytes, |w| w == "play-1")).unwrap();
        check_located(&result);
        result
    }

    fn edit(&mut self, request: &Value) -> Result<Value, EditError> {
        let bytes = serde_json::to_vec(request).unwrap();
        self.session(|s, frames, gate| s.edit(frames, gate, &bytes, |w| w == "play-1"))
    }

    fn value(&mut self, path: &str) -> Value {
        state(&mut self.app, path).0["value"].clone()
    }

    fn exec(&mut self, t: &Tmp, statements: &str) {
        let socket = self.socket.to_str().unwrap().to_string();
        let (code, v) = t.cli(&["exec", &socket, statements]);
        assert_eq!(code, Some(0), "{v}");
    }

    /// What must not change on a refused edit or a locate.
    fn snapshot(&mut self) -> Value {
        let brief = self.app.call("inspect", json!({"brief": true})).unwrap();
        let mut scene = state(&mut self.app, "").0["value"].clone();
        scene["glow"] = Value::Null; // recomputed by every tick
        let history = self.app.call("history", json!({})).unwrap()["entries"].as_array().unwrap().len();
        json!({"scene": scene, "generation": brief["generation"], "ir_hash": brief["ir_hash"],
               "granted": brief["caps"]["granted"], "history": history, "pid": self.app.peer_pid().unwrap()})
    }

    /// The color drawn for `role` of `object` in the newest recorded frame.
    fn drawn(&mut self, role: &str, object: Value) -> Value {
        let (base, frame) = self.render();
        let located = self.locate(&request(&base, &frame, json!({"role": role, "object": object})));
        assert_eq!(located["status"], "ok", "{located}");
        located["target"]["rgba"].clone()
    }
}

fn request(base: &Base, frame: &FrameId, select: Value) -> Value {
    json!({"schema": SCHEMA, "base": base, "frame": frame, "select": select})
}

/// An edit request built from a successful locate: its guard, an explicit scope and a change.
fn edit_from(located_request: &Value, located: &Value, scope: &str, change: Value) -> Value {
    assert_eq!(located["status"], "ok", "{located}");
    let mut edit = located_request.clone();
    edit["scope"] = json!(scope);
    edit["guard"] = located["guard"].clone();
    edit["change"] = change;
    edit
}

/// Every locate result has exactly the §8.8.2 members.
fn check_located(v: &Value) {
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    let mut want = vec!["affected", "base", "candidates", "current", "guard", "persistence", "reason", "scope", "source", "status", "target"];
    want.sort();
    let mut keys = keys;
    keys.sort();
    assert_eq!(keys, want, "{v}");
    assert_eq!(v["guard"].is_null(), v["status"] != "ok", "{v}");
}

fn object(index: u32, generation: u64) -> Value {
    json!({"space": "pieces", "index": index, "gen": generation})
}

fn code(e: &EditError) -> (&str, Option<&str>) {
    (e.code.as_str(), e.details["reason"].as_str())
}

fn wait_for(f: &mut Frontend, path: &str, want: Value) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.value(path) != want {
        assert!(Instant::now() < deadline, "{path} never became {want}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn live() -> Option<(Tmp, Frontend)> {
    let t = Tmp::new("oe");
    let (socket, gate) = t.start()?;
    let f = Frontend::new(&t, socket, gate, true);
    Some((t, f))
}

// ---- Instance edits ------------------------------------------------------------------------

#[test]
fn left_lookalike_fill_changes_only_that_instance() {
    let Some((t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let before = f.snapshot();

    // "left" alone matches the left lookalike and the other red sprite: no tie-breaking.
    let left = request(&base, &frame, json!({"role": "fill_color", "region": "left"}));
    let v = f.locate(&left);
    assert_eq!(v["status"], "ambiguous", "{v}");
    assert_eq!(v["candidates"].as_array().unwrap().len(), 2, "{v}");
    // The lookalikes share a color: color alone matches both.
    let v = f.locate(&request(&base, &frame, json!({"role": "fill_color", "color": "#0a0000"})));
    assert_eq!(v["status"], "ambiguous", "{v}");
    let objects: Vec<&Value> = v["candidates"].as_array().unwrap().iter().map(|c| &c["object"]).collect();
    assert_eq!(objects, [&object(0, 1), &object(1, 2)], "{v}");

    // Left + color + role: one instance, its typed place and value, no project source.
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "left", "color": "#0a0000"}));
    let v = f.locate(&select);
    assert_eq!(v["status"], "ok", "{v}");
    assert_eq!(v["target"]["object"], object(0, 1));
    assert_eq!(v["target"]["role"], "fill_color");
    assert_eq!(v["target"]["bounds"], json!({"x": 0, "y": 0, "width": 2, "height": 2}));
    assert_eq!(v["target"]["rgba"], json!([10, 0, 0, 255]));
    assert_eq!(v["scope"], "instance");
    assert_eq!(v["current"], json!({"path": "pieces[0].tint", "type": "u8", "type_hash": f.u8_hash, "value": 10}));
    assert_eq!(v["affected"], json!([object(0, 1)]));
    assert_eq!(v["source"], Value::Null);
    assert_eq!(v["persistence"], "state");
    assert_eq!(f.snapshot(), before, "a locate changes nothing");

    let result = f.edit(&edit_from(&select, &v, "instance", json!({"value": 99}))).unwrap();
    assert_eq!(result["persistence"], "state");
    assert_eq!(result["source_changed"], false);
    assert_eq!(result["durable"], false, "this host has no store");
    assert_eq!((result["previous"].clone(), result["value"].clone()), (json!(10), json!(99)));
    assert_eq!(result["generation"], json!(base.generation), "a state edit is not a new generation");

    // Only the selected instance changed; the lookalike and both materials did not.
    assert_eq!(f.value("pieces[0].tint"), json!(99));
    assert_eq!(f.value("pieces[1].tint"), json!(10));
    assert_eq!(f.value("materials"), json!([{"fill": 100, "shine": 1}, {"fill": 100, "shine": 1}]));
    let after = f.snapshot();
    assert_eq!((after["generation"].clone(), after["ir_hash"].clone(), after["pid"].clone(), after["granted"].clone()),
               (before["generation"].clone(), before["ir_hash"].clone(), before["pid"].clone(), before["granted"].clone()),
               "no restart, new generation or grant");
    // The application's next presentation shows the change on that sprite only.
    assert_eq!(f.drawn("fill_color", object(0, 1)), json!([99, 0, 0, 255]));
    assert_eq!(f.drawn("fill_color", object(1, 2)), json!([10, 0, 0, 255]));

    // Replaying the same guard is refused: the located value changed.
    let e = f.edit(&edit_from(&select, &v, "instance", json!({"value": 50}))).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("owner")), "{e:?}");
    assert_eq!(f.value("pieces[0].tint"), json!(99));
    drop(t);
}

#[test]
fn instance_request_on_a_shared_material_is_refused() {
    let Some((_t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "trim_color", "region": "right"}));
    let mut with_scope = select.clone();
    with_scope["scope"] = json!("instance");
    let v = f.locate(&with_scope);
    assert_eq!(v["status"], "scope_mismatch", "{v}");
    assert_eq!(v["scope"], "shared_asset");
    assert_eq!(v["affected"], json!([object(0, 1), object(1, 2)]), "the material is shared: {v}");

    let located = f.locate(&select);
    let before = f.snapshot();
    let e = f.edit(&edit_from(&select, &located, "instance", json!({"value": 7}))).unwrap_err();
    assert_eq!(e.code, "E_EDIT_SCOPE_MISMATCH", "{e:?}");
    assert_eq!((e.details["requested"].as_str(), e.details["resolved"].as_str()), (Some("instance"), Some("shared_asset")));
    assert_eq!(f.snapshot(), before, "refused without mutation");
}

#[test]
fn two_shared_materials_change_independently() {
    let Some((_t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    // Both materials look the same; the third sprite's trim is the only user of the second one.
    let v = f.locate(&request(&base, &frame, json!({"role": "trim_color", "color": "#006400"})));
    assert_eq!(v["status"], "ambiguous", "{v}");
    let select = request(&base, &frame, json!({"role": "trim_color", "region": {"x": 4, "y": 2, "width": 2, "height": 2}}));
    let v = f.locate(&select);
    assert_eq!(v["status"], "ok", "{v}");
    assert_eq!(v["scope"], "shared_asset");
    assert_eq!(v["target"]["owner"]["asset"], "mat-1");
    assert_eq!(v["affected"], json!([object(2, 3)]));
    assert_eq!(v["current"]["path"], "materials[1].fill");

    let result = f.edit(&edit_from(&select, &v, "shared_asset", json!({"value": 150}))).unwrap();
    assert_eq!(result["persistence"], "state");
    assert_eq!(f.value("materials"), json!([{"fill": 100, "shine": 1}, {"fill": 150, "shine": 1}]));
    assert_eq!(f.value("pieces[0].tint"), json!(10), "instances unchanged");

    // The first material affects both lookalikes, and only them.
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "trim_color", "region": "right"}));
    let v = f.locate(&select);
    assert_eq!(v["target"]["owner"]["asset"], "mat-0", "{v}");
    assert_eq!(v["affected"], json!([object(0, 1), object(1, 2)]));
    f.edit(&edit_from(&select, &v, "shared_asset", json!({"value": 20}))).unwrap();
    assert_eq!(f.value("materials"), json!([{"fill": 20, "shine": 1}, {"fill": 150, "shine": 1}]));
    assert_eq!(f.drawn("trim_color", object(0, 1)), json!([0, 20, 0, 255]));
    assert_eq!(f.drawn("trim_color", object(1, 2)), json!([0, 20, 0, 255]));
    assert_eq!(f.drawn("trim_color", object(2, 3)), json!([0, 150, 0, 255]));

    // A material changed after the frame: its located revision no longer holds.
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "trim_color", "region": "right"}));
    let v = f.locate(&select);
    f.exec(&_t, "state.materials[0].shine = 2u8;");
    let e = f.edit(&edit_from(&select, &v, "shared_asset", json!({"value": 1}))).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("owner")), "{e:?}");
    assert_eq!(f.value("materials[0]"), json!({"fill": 20, "shine": 2}));
    let v = f.locate(&select);
    assert_eq!((v["status"].as_str(), v["reason"].as_str()), (Some("no_match"), Some("owner_changed")), "{v}");
}

#[test]
fn deleted_and_reused_instance_is_refused() {
    let Some((t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right"}));
    let v = f.locate(&select);
    assert_eq!(v["target"]["object"], object(1, 2), "{v}");
    let edit = edit_from(&select, &v, "instance", json!({"value": 77}));

    // Deleted after the frame was drawn.
    f.exec(&t, "state.pieces[1].gen = 0u64;");
    let before = f.snapshot();
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("object")), "{e:?}");
    let v2 = f.locate(&select);
    assert_eq!((v2["status"].as_str(), v2["reason"].as_str()), (Some("no_match"), Some("object_not_live")), "{v2}");

    // The slot is reused by a new object with the same look: still not the selected lifetime.
    f.exec(&t, "state.pieces[1].gen = 9u64;");
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("object")), "{e:?}");
    let mut after = f.snapshot();
    after["scene"]["pieces"][1]["gen"] = json!(0);
    after["history"] = before["history"].clone();
    assert_eq!(after, before, "refusals make no edit");

    // A new presentation names the new lifetime, which can be edited.
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right"}));
    let v = f.locate(&select);
    assert_eq!(v["target"]["object"], object(1, 9), "{v}");
    f.edit(&edit_from(&select, &v, "instance", json!({"value": 77}))).unwrap();
    assert_eq!(f.value("pieces[1]"), json!({"gen": 9, "tint": 77, "material": 0, "x": 10}));
}

// ---- Code edits ----------------------------------------------------------------------------

fn shade_patch(base: &Base, body: &str, extra: &str) -> String {
    format!("patch scene base #{} {{\n    fn shade(tint: u8) -> u8 {{\n        {body}\n    }}\n{extra}}}\n", base.ir_hash)
}

#[test]
fn producer_rule_is_a_scope_checked_patch() {
    let Some((t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "glow_color"}));
    let v = f.locate(&select);
    assert_eq!(v["status"], "ok", "{v}");
    assert_eq!(v["scope"], "producer");
    assert_eq!(v["persistence"], "code");
    assert_eq!(v["current"], Value::Null);
    assert_eq!(v["source"]["def"], json!({"kind": "function", "name": "shade"}));
    assert_eq!(v["source"]["text"], "fn shade(tint: u8) -> u8 {\n    return tint;\n}", "only the producer's source: {v}");

    // A state-scope request cannot reach a code rule.
    let e = f.edit(&edit_from(&select, &v, "instance", json!({"value": 1}))).unwrap_err();
    assert_eq!(e.code, "E_EDIT_SCOPE_MISMATCH", "{e:?}");

    // A patch that also changes another definition, or misses the producer, is refused.
    let before = f.snapshot();
    let wider = shade_patch(&base, "return tint;", "\n    fn scene.step(inout s: Scene, _dt: f64) -> void {\n        s.glow = 1u8;\n    }\n");
    let e = f.edit(&edit_from(&select, &v, "producer", json!({"patch": wider}))).unwrap_err();
    assert_eq!(e.code, "E_EDIT_SCOPE_MISMATCH", "{e:?}");
    assert_eq!(e.details["changed"], json!([{"kind": "function", "name": "scene.step"}]), "{e:?}");
    let unrelated = format!("patch scene base #{} {{\n    fn rule(tint: u8) -> u8 {{\n        return tint;\n    }}\n}}\n", base.ir_hash);
    let e = f.edit(&edit_from(&select, &v, "producer", json!({"patch": unrelated}))).unwrap_err();
    assert_eq!(e.code, "E_EDIT_SCOPE_MISMATCH", "{e:?}");
    // A patch anchored to another program is the patch's error; the live base did not move.
    let other = Base { ir_hash: "0".repeat(64), ..base.clone() };
    let e = f.edit(&edit_from(&select, &v, "producer", json!({"patch": shade_patch(&other, "return 1u8;", "")}))).unwrap_err();
    assert_ne!(e.code, "E_NAVIGATION_STALE_BASE", "{e:?}");
    assert!(e.details["diagnostics"].as_array().is_some_and(|d| !d.is_empty()), "{e:?}");
    assert_eq!(f.snapshot(), before, "refused patches change nothing");

    // A newly introduced rule called from the producer: verified, built and committed live.
    let rule = shade_patch(&base, "return rule(tint);", "\n    fn rule(tint: u8) -> u8 {\n        return 255u8 - tint;\n    }\n");
    let result = f.edit(&edit_from(&select, &v, "producer", json!({"patch": rule}))).unwrap();
    assert_eq!(result["persistence"], "code");
    assert_eq!(result["source_changed"], true);
    assert_eq!(result["added"], json!([{"kind": "function", "name": "rule"}]));
    assert_eq!(result["generation"], json!(base.generation + 1));
    let after = f.snapshot();
    assert_eq!(after["ir_hash"], result["ir_hash"]);
    assert_eq!((after["pid"].clone(), after["granted"].clone()), (before["pid"].clone(), before["granted"].clone()), "no restart or grant");
    assert_eq!(after["scene"], before["scene"], "a code edit leaves state alone");
    // The application's next step applies the new rule; its next frame shows it.
    wait_for(&mut f, "glow", json!(245));

    // The old guard names the replaced generation.
    let e = f.edit(&edit_from(&select, &v, "producer", json!({"patch": shade_patch(&base, "return 1u8;", "")}))).unwrap_err();
    assert_eq!(e.code, "E_NAVIGATION_STALE_BASE", "{e:?}");
    assert_eq!(e.details["expected"], json!(base));
    assert_eq!(e.details["actual"]["generation"], json!(base.generation + 1));

    // A fresh frame resolves to the edited producer with its new source.
    let (base2, frame2) = f.render();
    let v = f.locate(&request(&base2, &frame2, json!({"role": "glow_color"})));
    assert_eq!(v["source"]["text"], "fn shade(tint: u8) -> u8 {\n    return rule(tint);\n}", "{v}");
    assert_eq!(f.drawn("glow_color", json!({"space": "fx", "index": 0, "gen": base2.generation})), json!([0, 0, 245, 255]));
    drop(t);
}

#[test]
fn producer_requires_a_stable_role_binding() {
    let Some((_t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "glow_color"}));
    let located = f.locate(&select);
    let edit = edit_from(&select, &located, "producer", json!({"patch": shade_patch(&base, "return 1u8;", "")}));
    let before = f.snapshot();

    f.bindings.named_spaces.get_mut("fx").unwrap().get_mut(&0).unwrap().producer_roles.clear();
    let result = f.locate(&select);
    assert_eq!((result["status"].as_str(), result["reason"].as_str()), (Some("unsupported"), Some("no_producer_binding")));
    assert_eq!(code(&f.edit(&edit).unwrap_err()), ("E_EDIT_UNSUPPORTED", Some("no_producer_binding")));

    f.bindings.named_spaces.get_mut("fx").unwrap().get_mut(&0).unwrap().producer_roles.insert(
        "glow_color".into(), Def { kind: DefKind::Function, name: "other".into() },
    );
    let result = f.locate(&select);
    assert_eq!((result["status"].as_str(), result["reason"].as_str()), (Some("no_match"), Some("owner_changed")));
    assert_eq!(code(&f.edit(&edit).unwrap_err()), ("E_NAVIGATION_STALE_SELECTION", Some("owner")));

    f.bindings.named_spaces.get_mut("fx").unwrap().get_mut(&0).unwrap().root = "missing".into();
    assert_eq!(code(&f.edit(&edit).unwrap_err()), ("E_EDIT_UNSUPPORTED", Some("binding_path")));
    assert_eq!(f.snapshot(), before, "unproved producer edits do not mutate the host");
}

#[test]
fn recyclable_producer_is_refused_even_during_a_cell_thread_reuse() {
    let Some((t, mut f)) = live() else { return };
    let draw = Drawable {
        bounds: Bounds { x: 8, y: 0, width: 2, height: 2 },
        rgba: [0, 0, 10, 255],
        binding: Some(Binding {
            object: ObjectId { space: "pieces".into(), index: 1, generation: 2 },
            role: "glow_color".into(),
            owner: Some(Owner::Producer { function: Def { kind: DefKind::Function, name: "shade".into() } }),
        }),
    };
    let (base, frame) = f.render_with(&[draw]);
    let select = request(&base, &frame, json!({"role": "glow_color", "object": object(1, 2)}));
    let located = f.locate(&select);
    assert_eq!((located["status"].as_str(), located["reason"].as_str()), (Some("unsupported"), Some("producer_lifetime")));
    assert!(located["guard"].is_null());

    // A caller can manufacture a guard; it must not bypass the same refusal.
    let mut edit = select.clone();
    edit["scope"] = json!("producer");
    edit["guard"] = json!({
        "base": base, "frame": frame, "select": select["select"], "object": object(1, 2),
        "owner": located["target"]["owner"], "current": null,
    });
    edit["change"] = json!({"patch": shade_patch(&base, "return 1u8;", "")});
    for generation in [0, 9] {
        f.exec(&t, &format!("state.pieces[1].gen = {generation}u64;"));
        let before = f.snapshot();
        assert_eq!(code(&f.edit(&edit).unwrap_err()), ("E_EDIT_UNSUPPORTED", Some("producer_lifetime")));
        assert_eq!(f.snapshot(), before, "removal or reuse must not install a patch");
    }

    struct ReuseDuringLookup<'a> {
        frames: &'a mut RecordedFrames,
        tmp: &'a Tmp,
        socket: String,
    }
    impl FrameSource for ReuseDuringLookup<'_> {
        fn window_id(&self) -> &str { self.frames.window_id() }
        fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
            let result = self.frames.lookup(frame, base);
            let (status, reply) = self.tmp.cli(&["exec", &self.socket, "state.pieces[1].gen = 10u64;"]);
            assert_eq!(status, Some(0), "{reply}");
            result
        }
        fn guard_sequence(&mut self, frame: &FrameId, base: &Base) -> Result<Option<u64>, ()> {
            self.frames.guard_sequence(frame, base)
        }
    }

    f.exec(&t, "state.pieces[1].gen = 2u64;");
    let before = f.snapshot();
    let socket = f.socket.to_str().unwrap().to_owned();
    let bytes = serde_json::to_vec(&edit).unwrap();
    let error = f.session(|s, frames, gate| {
        let mut racing = ReuseDuringLookup { frames, tmp: &t, socket };
        s.edit(&mut racing, gate, &bytes, |w| w == "play-1")
    }).unwrap_err();
    assert_eq!(code(&error), ("E_EDIT_UNSUPPORTED", Some("producer_lifetime")));
    let after = f.snapshot();
    assert_eq!(after["scene"]["pieces"][1]["gen"], 10);
    assert_eq!(after["generation"], before["generation"]);
    assert_eq!(after["ir_hash"], before["ir_hash"], "the racing cell-thread reuse did not install the patch");
}

// ---- Stale bases and frames ---------------------------------------------------------------

struct LoseFrameAtGate<'a> {
    frames: &'a mut RecordedFrames,
    close: bool,
    lookups: usize,
}

impl FrameSource for LoseFrameAtGate<'_> {
    fn window_id(&self) -> &str { self.frames.window_id() }

    fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup {
        self.lookups += 1;
        if self.lookups == 2 {
            if self.close {
                self.frames.close();
            } else {
                for _ in 0..8 {
                    self.frames.present(SIZE, [0; 3], &[], Some(base)).unwrap();
                }
            }
        }
        self.frames.lookup(frame, base)
    }
}

#[test]
fn frame_loss_after_selection_refuses_state_and_producer_dispatch() {
    let Some((_t, mut f)) = live() else { return };
    for producer in [false, true] {
        for close in [false, true] {
            let (base, frame) = f.render();
            let select = request(&base, &frame, if producer {
                json!({"role": "glow_color"})
            } else {
                json!({"role": "fill_color", "object": object(0, 1)})
            });
            let located = f.locate(&select);
            let edit = if producer {
                edit_from(&select, &located, "producer", json!({"patch": shade_patch(&base, "return 99u8;", "")}))
            } else {
                edit_from(&select, &located, "instance", json!({"value": 99}))
            };
            let before = f.snapshot();
            let bytes = serde_json::to_vec(&edit).unwrap();
            let error = f.session(|session, frames, gate| {
                let mut raced = LoseFrameAtGate { frames, close, lookups: 0 };
                let result = session.edit(&mut raced, gate, &bytes, |_| true);
                assert_eq!(raced.lookups, 2, "loss must occur at dispatch");
                result.unwrap_err()
            });
            assert_eq!(code(&error), ("E_NAVIGATION_STALE_SELECTION", Some("frame")), "{error:?}");
            let after = f.snapshot();
            for key in ["scene", "generation", "ir_hash", "granted"] {
                assert_eq!(after[key], before[key], "{key}");
            }
            f.frames = RecordedFrames::new("play-1", true).unwrap();
        }
    }
}

#[test]
fn stale_generation_and_frames_are_refused_without_mutation() {
    let Some((t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right"}));
    let located = f.locate(&select);
    let edit = edit_from(&select, &located, "instance", json!({"value": 5}));

    // Another writer commits a new generation.
    let next = SCENE.replace("return tint;", "return tint + 0u8;");
    std::fs::write(t.path("next.zorn"), next).unwrap();
    let socket = f.socket.to_str().unwrap().to_string();
    let (code_, v) = t.cli(&["apply", &socket, t.path("next.zorn").to_str().unwrap(), "--base", &base.ir_hash]);
    assert_eq!(code_, Some(0), "{v}");
    let before = f.snapshot();
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(e.code, "E_NAVIGATION_STALE_BASE", "{e:?}");
    assert_eq!(e.details["expected"], json!(base));
    assert_eq!(e.details["actual"]["generation"], json!(base.generation + 1));
    let e = f.session(|s, frames, _| s.locate(frames, &serde_json::to_vec(&select).unwrap(), |_| true)).unwrap_err();
    assert_eq!(e.code, "E_NAVIGATION_STALE_BASE");
    assert_eq!(f.snapshot(), before);

    // The host itself refuses a pinned generation that is not active, for units and patches.
    let current = f.base();
    let mut raw = Client::connect(&f.socket).unwrap();
    let wrong = current.generation + 7;
    let err = raw.call("exec", json!({"so_path": "/nonexistent", "base_ir_hash": current.ir_hash, "base_generation": wrong})).unwrap_err();
    assert_eq!(err.code, "E_UNIT_STALE_BASE");
    assert_eq!((err.details["active_generation"].as_u64(), err.details["request_generation"].as_u64()), (Some(current.generation), Some(wrong)));
    let err = raw.call("patch", json!({"so_path": "/nonexistent", "ir_hash": current.ir_hash, "base_ir_hash": current.ir_hash, "base_generation": wrong})).unwrap_err();
    assert_eq!(err.code, "E_PATCH_STALE_BASE");
    assert_eq!(err.details["active_generation"].as_u64(), Some(current.generation));
    let err = raw.call("exec", json!({"so_path": "/nonexistent", "base_ir_hash": current.ir_hash, "base_generation": current.generation})).unwrap_err();
    assert_eq!(err.code, "E_LOAD_FAILED", "a matching generation passes on to the next gate");

    // Evicted frames are missed, never replaced by a newer one.
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right"}));
    let located = f.locate(&select);
    let edit = edit_from(&select, &located, "instance", json!({"value": 5}));
    for _ in 0..8 {
        f.render();
    }
    let v = f.locate(&select);
    assert_eq!(v["status"], "frame_missed", "{v}");
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("frame")), "{e:?}");
    assert_eq!(f.value("pieces[1].tint"), json!(10));
}

#[test]
fn scene_guard_pins_the_exact_presentation() {
    let Some((_t, mut f)) = live() else { return };
    let (base, first) = f.render();
    let select = json!({"role": "fill_color", "at": {"x": 1, "y": 1}});
    let first_request = request(&base, &first, select.clone());
    let first_located = f.locate(&first_request);
    assert_eq!(first_located["guard"]["frame"], json!(first));
    let frame_only = zorn_cli::observation_edit::select_frame(
        &mut f.frames, &serde_json::to_vec(&first_request).unwrap(), &base, |_| true,
    ).unwrap();
    assert_eq!(frame_only["guard"]["frame"], json!(first));

    let (same_base, second) = f.render();
    assert_eq!(same_base, base);
    assert_ne!(first, second);
    let second_request = request(&base, &second, select.clone());
    let second_located = f.locate(&second_request);
    assert_eq!(first_located["target"], second_located["target"]);
    for key in ["base", "select", "object", "owner", "current"] {
        assert_eq!(first_located["guard"][key], second_located["guard"][key], "{key}");
    }
    assert_eq!(second_located["guard"]["frame"], json!(second));

    let edit = edit_from(&first_request, &first_located, "instance", json!({"value": 10}));
    let before = f.snapshot();
    let mut substituted = edit.clone();
    substituted["frame"] = json!(second);
    let e = f.edit(&substituted).unwrap_err();
    assert_eq!(code(&e), ("E_BAD_REQUEST", Some("guard")), "{e:?}");
    let mut unpinned = edit.clone();
    unpinned["guard"].as_object_mut().unwrap().remove("frame");
    let e = f.edit(&unpinned).unwrap_err();
    assert_eq!(e.code, "E_BAD_REQUEST", "{e:?}");
    let mut wrong_window = edit.clone();
    wrong_window["guard"]["frame"]["window"] = json!("another-window");
    let e = f.edit(&wrong_window).unwrap_err();
    assert_eq!(code(&e), ("E_BAD_REQUEST", Some("guard")), "{e:?}");
    assert_eq!(f.snapshot(), before, "invalid guards make no change");

    // A newer presentation alone does not invalidate the original.
    f.edit(&edit).unwrap();
    let before_eviction = f.snapshot();
    let mut latest = second;
    for _ in 0..8 {
        latest = f.render().1;
    }
    assert_eq!(f.locate(&first_request)["status"], "frame_missed");
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(code(&e), ("E_NAVIGATION_STALE_SELECTION", Some("frame")), "{e:?}");
    let latest_request = request(&base, &latest, select);
    let latest_located = f.locate(&latest_request);
    assert_eq!(first_located["target"], latest_located["target"]);
    substituted["frame"] = json!(latest);
    let e = f.edit(&substituted).unwrap_err();
    assert_eq!(code(&e), ("E_BAD_REQUEST", Some("guard")), "{e:?}");
    assert_eq!(f.snapshot(), before_eviction, "eviction and substitution make no change");
    f.edit(&edit_from(&latest_request, &latest_located, "instance", json!({"value": 77}))).unwrap();
    assert_eq!(f.value("pieces[0].tint"), json!(77));
}

#[test]
fn unsupported_ambiguous_and_managed_cases_make_no_change() {
    let Some((t, mut f)) = live() else { return };
    // An unattributed draw in the selected region leaves the candidate set unknown, and an object
    // space without a state binding cannot be edited.
    let decal = Drawable { bounds: Bounds { x: 12, y: 0, width: 1, height: 1 }, rgba: [10, 0, 0, 255], binding: None };
    let banner = Drawable {
        bounds: Bounds { x: 12, y: 3, width: 1, height: 1 },
        rgba: [1, 2, 3, 255],
        binding: Some(Binding {
            object: ObjectId { space: "banners".into(), index: 0, generation: 1 },
            role: "banner_color".into(),
            owner: Some(Owner::Instance {
                field: Def { kind: DefKind::Field, name: "Piece.tint".into() },
                place: "tint".into(),
                type_hash: f.u8_hash.clone(),
            }),
        }),
    };
    let (base, frame) = f.render_with(&[decal, banner]);
    let before = f.snapshot();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right", "color": "#0a0000"}));
    let v = f.locate(&select);
    assert_eq!(v["status"], "ambiguous", "{v}");
    assert!(v["candidates"].as_array().unwrap().iter().any(|c| c["object"].is_null()), "{v}");

    // Without a filter the unattributed decal could be the banner too.
    let v = f.locate(&request(&base, &frame, json!({"role": "banner_color"})));
    assert_eq!(v["status"], "ambiguous", "{v}");
    let banner_select = request(&base, &frame, json!({"role": "banner_color", "color": "#010203"}));
    let v = f.locate(&banner_select);
    assert_eq!((v["status"].as_str(), v["reason"].as_str()), (Some("unsupported"), Some("no_space_binding")), "{v}");
    let mut edit = banner_select.clone();
    edit["scope"] = json!("instance");
    edit["guard"] = json!({"base": base, "frame": frame, "select": banner_select["select"], "object": {"space": "banners", "index": 0, "gen": 1},
        "owner": v["target"]["owner"], "current": null});
    edit["change"] = json!({"value": 1});
    let e = f.edit(&edit).unwrap_err();
    assert_eq!(code(&e), ("E_EDIT_UNSUPPORTED", Some("no_space_binding")), "{e:?}");

    // A point pick is the §8.8 property_owners query: an overlap is ambiguous.
    let v = f.locate(&request(&base, &frame, json!({"role": "fill_color", "at": {"x": 12, "y": 0}})));
    assert_eq!(v["status"], "no_match", "{v}");
    let v = f.locate(&request(&base, &frame, json!({"role": "fill_color", "at": {"x": 1, "y": 1}})));
    assert_eq!((v["status"].as_str(), v["target"]["object"].clone()), (Some("ok"), object(0, 1)), "{v}");

    // Unauthorized windows and malformed requests are refused before any lookup.
    let bytes = serde_json::to_vec(&select).unwrap();
    let e = f.session(|s, frames, _| s.locate(frames, &bytes, |_| false)).unwrap_err();
    assert_eq!(e.code, "E_NAVIGATION_DENIED");
    let e = f.session(|s, frames, _| s.locate(frames, br#"{"schema":"zorn.observation-edit/v1"}"#, |_| true)).unwrap_err();
    assert_eq!(e.code, "E_BAD_REQUEST");

    // A managed base only yields a source proposal for the managed path.
    let mut managed = base.clone();
    managed.commit_id = Some(12);
    let mut proposal = request(&managed, &frame, json!({"role": "glow_color"}));
    proposal["scope"] = json!("producer");
    proposal["guard"] = json!({"base": managed, "frame": frame, "select": proposal["select"], "object": {"space": "fx", "index": 0, "gen": 1},
        "owner": {"kind": "producer", "function": {"kind": "function", "name": "shade"}}, "current": null});
    proposal["change"] = json!({"patch": "patch scene base #00 {}"});
    let e = f.edit(&proposal).unwrap_err();
    assert_eq!(code(&e), ("E_EDIT_UNSUPPORTED", Some("managed_proposal")), "{e:?}");
    assert_eq!(e.details["proposal"]["commit_id"], json!(12));
    proposal["scope"] = json!("instance");
    proposal["change"] = json!({"value": 1});
    let e = f.edit(&proposal).unwrap_err();
    assert_eq!(code(&e), ("E_EDIT_UNSUPPORTED", Some("managed_source_only")), "{e:?}");
    assert_eq!(f.snapshot(), before, "none of these changed the program or state");

    // A window without semantic observations reports an unsupported renderer.
    let (unused_gate, _) = FrameGate::channel(&mut Command::new(BIN)).unwrap();
    let mut raw = Frontend::new(&t, f.socket.clone(), unused_gate, false);
    let (base, frame) = raw.render();
    let v = raw.locate(&request(&base, &frame, json!({"role": "fill_color"})));
    assert_eq!(v["status"], "unsupported_renderer", "{v}");
}

#[test]
fn resolver_source_names_no_benchmark_tasks() {
    // The resolver is generic: no benchmark task identifiers or fixture names.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/observation_edit");
    let mut text = std::fs::read_to_string(dir.with_extension("rs")).unwrap();
    text += &std::fs::read_to_string(dir.join("apply.rs")).unwrap();
    for word in ["task-", "task_id", "grid-runner", "pieces", "mat-"] {
        assert!(!text.contains(word), "resolver mentions {word}");
    }
}

// Named fields mirror the sandbox's fixed entity slots rather than an entity array.
const NAMED_SCENE: &str = r#"enum MaterialId { Car, Trunk, Other }
struct Color { x: f32, y: f32, z: f32 }
struct Material { base_color: Color, emissive: f32 }
struct Entity { material: MaterialId, material_override: Option<Material>, marker: f32 }
struct Materials { car: Material, trunk: Material, other: Material }
struct World { car: Entity, tree_a: Entity, tree_b: Entity, other: Entity, materials: Materials }
struct Scene { world: World }
cell scene { state: Scene; }
fn scene.init() -> Scene {
    return Scene { world: World {
        car: Entity { material: MaterialId::Car, material_override: None, marker: 0.0 },
        tree_a: Entity { material: MaterialId::Trunk, material_override: None, marker: 0.0 },
        tree_b: Entity { material: MaterialId::Trunk, material_override: None, marker: 0.0 },
        other: Entity { material: MaterialId::Other, material_override: None, marker: 0.0 },
        materials: Materials {
            car: Material { base_color: Color { x: 0.25, y: 0.5, z: 0.75 }, emissive: 0.0 },
            trunk: Material { base_color: Color { x: 0.5, y: 0.25, z: 0.125 }, emissive: 0.0 },
            other: Material { base_color: Color { x: 0.75, y: 0.5, z: 0.25 }, emissive: 0.0 },
        },
    } };
}
fn scene.step(inout _s: Scene, _dt: f64) -> void {}
"#;

const NAMES: [&str; 4] = ["car", "tree_a", "tree_b", "other"];

fn named_live() -> Option<(Tmp, Frontend)> {
    let t = Tmp::new("named");
    std::fs::write(t.path("scene.zorn"), NAMED_SCENE).unwrap();
    let (socket, gate) = t.start()?;
    let mut app = Client::connect(&socket).unwrap();
    let target = navigation_resolver::target_id(&app).unwrap();
    let mut bindings = StateBindings::default();
    let mut objects = std::collections::BTreeMap::new();
    for (index, name) in NAMES.iter().enumerate() {
        let variant = match *name { "car" => "Car", "other" => "Other", _ => "Trunk" };
        let asset = variant.to_ascii_lowercase();
        let checks = vec![
            OwnerCheck { path: "material".into(), value: json!(variant) },
            OwnerCheck { path: "material_override".into(), value: Value::Null },
        ];
        objects.insert(index as u32, NamedObjectBinding {
            root: format!("world.{name}"),
            shared_assets: [(asset, checks)].into_iter().collect(),
            producer_roles: Default::default(),
        });
    }
    bindings.named_spaces.insert("entities".into(), objects);
    for asset in ["car", "trunk", "other"] {
        bindings.materials.insert(asset.into(), MaterialBinding { path: format!("world.materials.{asset}") });
    }
    let u8_hash = state(&mut app, "world.car.material_override").0["type_hash"].as_str().unwrap().into();
    let f = Frontend {
        socket, app, target, gate, frames: RecordedFrames::new("play-1", true).unwrap(),
        bindings, store: t.path("nav"), u8_hash,
    };
    Some((t, f))
}

fn named_object(index: u32, base: &Base) -> Value {
    json!({"space": "entities", "index": index, "gen": base.generation})
}

fn named_render(f: &mut Frontend) -> (Base, FrameId) {
    named_render_generation(f, false)
}

fn named_render_generation(f: &mut Frontend, stale: bool) -> (Base, FrameId) {
    let base = f.base();
    let mut draws = Vec::new();
    for (index, name) in NAMES.iter().enumerate() {
        let root = format!("world.{name}");
        let entity = f.value(&root);
        let asset = entity["material"].as_str().unwrap().to_ascii_lowercase();
        let (material, raw) = state(&mut f.app, &format!("world.materials.{asset}"));
        let effective = if entity["material_override"].is_null() {
            &material["value"]
        } else {
            &entity["material_override"]["some"]
        };
        let red = (effective["base_color"]["x"].as_f64().unwrap() * 200.0) as u8;
        let object = ObjectId { space: "entities".into(), index: index as u32, generation: base.generation + u64::from(stale) };
        for (row, role, owner) in [
            (0, "override", Owner::Instance {
                field: Def { kind: DefKind::Field, name: "Entity.material_override".into() },
                place: "material_override".into(), type_hash: f.u8_hash.clone(),
            }),
            (1, "marker", Owner::Instance {
                field: Def { kind: DefKind::Field, name: "Entity.marker".into() },
                place: "marker".into(),
                type_hash: state(&mut f.app, &format!("{root}.marker")).0["type_hash"].as_str().unwrap().into(),
            }),
            (2, "material", if entity["material_override"].is_null() {
                Owner::SharedAsset { asset, revision: material_revision(&raw), member: "base_color".into() }
            } else {
                Owner::Instance {
                    field: Def { kind: DefKind::Field, name: "Entity.material_override".into() },
                    place: "material_override".into(), type_hash: f.u8_hash.clone(),
                }
            }),
        ] {
            draws.push(Drawable {
                bounds: Bounds { x: index as u32 * 4, y: row, width: 2, height: 1 },
                rgba: [red, 0, 0, 255],
                binding: Some(Binding { object: object.clone(), role: role.into(), owner: Some(owner) }),
            });
        }
    }
    let frame = f.frames.present(SIZE, [0, 0, 0], &draws, Some(&base)).unwrap();
    (base, frame)
}

fn named_locate(f: &mut Frontend, index: u32, role: &str) -> (Base, Value, Value) {
    let (base, frame) = named_render(f);
    let select = request(&base, &frame, json!({"role": role, "object": named_object(index, &base)}));
    let located = f.locate(&select);
    assert_eq!(located["status"], "ok", "{located}");
    (base, select, located)
}

fn named_drawn(f: &mut Frontend, index: u32) -> Value {
    named_locate(f, index, "material").2["target"]["rgba"].clone()
}

#[test]
fn named_overrides_and_shared_materials_render_independently() {
    let Some((_t, mut f)) = named_live() else { return };
    let before = f.value("world");
    let (_, select, located) = named_locate(&mut f, 0, "override");
    assert_eq!(located["current"]["value"], Value::Null);
    let override_ = json!({"some": {"base_color": {"x": 0.875, "y": 0.125, "z": 0.5}, "emissive": 0.25}});
    f.edit(&edit_from(&select, &located, "instance", json!({"value": override_}))).unwrap();
    let mut expected = before.clone();
    expected["car"]["material_override"] = override_.clone();
    assert_eq!(f.value("world"), expected);
    assert_eq!(named_drawn(&mut f, 0), json!([175, 0, 0, 255]));
    let (_, select, located) = named_locate(&mut f, 0, "override");
    let updated = json!({"some": {"base_color": {"x": 0.625, "y": 0.125, "z": 0.5}, "emissive": 0.25}});
    f.edit(&edit_from(&select, &located, "instance", json!({"value": updated}))).unwrap();
    expected["car"]["material_override"] = updated;
    assert_eq!(f.value("world"), expected);

    let (base, select, located) = named_locate(&mut f, 1, "material");
    assert_eq!(located["affected"], json!([named_object(1, &base), named_object(2, &base)]));
    f.edit(&edit_from(&select, &located, "shared_asset", json!({"value": {"x": 0.125, "y": 0.25, "z": 0.125}}))).unwrap();
    expected["materials"]["trunk"]["base_color"]["x"] = json!(0.125);
    assert_eq!(f.value("world"), expected);
    assert_eq!(named_drawn(&mut f, 0), json!([125, 0, 0, 255]));
    assert_eq!(named_drawn(&mut f, 1), json!([25, 0, 0, 255]));
    assert_eq!(named_drawn(&mut f, 2), json!([25, 0, 0, 255]));
    assert_eq!(named_drawn(&mut f, 3), json!([150, 0, 0, 255]));
}

/// Run the exact unit returned by a successful edit after changing its guarded inputs.
fn assert_unit_refuses(t: &Tmp, f: &mut Frontend, source: &str, result: u64) {
    let mut before = f.value("");
    if let Some(fields) = before.as_object_mut() { fields.remove("glow"); }
    let socket = f.socket.to_str().unwrap().to_string();
    let (status, reply) = t.cli(&["exec", &socket, source, "--returns", "u8"]);
    assert_eq!(status, Some(0), "{reply}");
    assert_eq!(reply["result"]["value"], json!(result), "{reply}");
    let mut after = f.value("");
    if let Some(fields) = after.as_object_mut() { fields.remove("glow"); }
    assert_eq!(after, before, "the cell-thread guard must not write");
}

#[test]
fn generated_units_recheck_owner_value_and_zero_in_the_cell_thread() {
    let Some((t, mut f)) = named_live() else { return };
    let (_, select, located) = named_locate(&mut f, 1, "material");
    let applied = f.edit(&edit_from(&select, &located, "shared_asset", json!({"value": {"x": 0.5, "y": 0.25, "z": 0.125}}))).unwrap();
    let shared = applied["unit"].as_str().unwrap();
    for (mutation, restore) in [
        ("state.world.tree_a.material = MaterialId::Other;", "state.world.tree_a.material = MaterialId::Trunk;"),
        ("state.world.tree_a.material_override = Some(Material { base_color: Color { x: 0.5, y: 0.25, z: 0.125 }, emissive: 0.0 });",
         "state.world.tree_a.material_override = None;"),
        ("state.world.materials.trunk.emissive = 0.5f32;", "state.world.materials.trunk.emissive = 0.0f32;"),
    ] {
        f.exec(&t, mutation);
        assert_unit_refuses(&t, &mut f, shared, 2);
        f.exec(&t, restore);
    }
    let (_, select, located) = named_locate(&mut f, 0, "marker");
    let applied = f.edit(&edit_from(&select, &located, "instance", json!({"value": 0.0}))).unwrap();
    let positive_zero = applied["unit"].as_str().unwrap();
    f.exec(&t, "state.world.car.marker = -0.0f32;");
    assert_unit_refuses(&t, &mut f, positive_zero, 2);

    let (_, select, located) = named_locate(&mut f, 0, "override");
    let replacement = json!({"some": {"base_color": {"x": 0.875, "y": 0.125, "z": 0.5}, "emissive": 0.25}});
    let applied = f.edit(&edit_from(&select, &located, "instance", json!({"value": replacement}))).unwrap();
    let previously_none = applied["unit"].as_str().unwrap();
    assert_unit_refuses(&t, &mut f, previously_none, 2);
}

#[test]
fn generated_array_unit_rechecks_lifetime_in_the_cell_thread() {
    let Some((t, mut f)) = live() else { return };
    let (base, frame) = f.render();
    let select = request(&base, &frame, json!({"role": "fill_color", "region": "right"}));
    let located = f.locate(&select);
    let applied = f.edit(&edit_from(&select, &located, "instance", json!({"value": 10}))).unwrap();
    let unit = applied["unit"].as_str().unwrap();
    f.exec(&t, "state.pieces[1].gen = 9u64;");
    assert_unit_refuses(&t, &mut f, unit, 1);
}

#[test]
fn named_stale_owner_material_and_generation_are_refused() {
    let Some((t, mut f)) = named_live() else { return };
    for mutation in [
        "state.world.tree_a.material = MaterialId::Other;",
        "state.world.tree_a.material_override = Some(Material { base_color: Color { x: 0.5, y: 0.25, z: 0.125 }, emissive: 0.0 });",
        "state.world.materials.trunk.emissive = 0.5f32;",
    ] {
        let (_, select, located) = named_locate(&mut f, 1, "material");
        let edit = edit_from(&select, &located, "shared_asset", json!({"value": {"x": 0.75, "y": 0.25, "z": 0.125}}));
        f.exec(&t, mutation);
        let before = f.snapshot();
        let error = f.edit(&edit).unwrap_err();
        assert_eq!(code(&error), ("E_NAVIGATION_STALE_SELECTION", Some("owner")), "{error:?}");
        assert_eq!(f.snapshot(), before);
        f.exec(&t, "state.world.tree_a.material = MaterialId::Trunk; state.world.tree_a.material_override = None; state.world.materials.trunk.emissive = 0.0f32;");
    }
    let (base, frame) = named_render_generation(&mut f, true);
    let select = request(&base, &frame, json!({"role": "override", "object": {"space": "entities", "index": 0, "gen": base.generation + 1}}));
    let before = f.snapshot();
    let located = f.locate(&select);
    assert_ne!(located["status"], "ok", "{located}");
    assert_eq!(f.snapshot(), before);

    let (base, select, located) = named_locate(&mut f, 0, "override");
    let edit = edit_from(&select, &located, "instance", json!({"value": null}));
    std::fs::write(t.path("next.zorn"), NAMED_SCENE.replace("_dt: f64", "_elapsed: f64")).unwrap();
    let socket = f.socket.to_str().unwrap().to_string();
    let (status, result) = t.cli(&["apply", &socket, t.path("next.zorn").to_str().unwrap(), "--base", &base.ir_hash]);
    assert_eq!(status, Some(0), "{result}");
    let before = f.snapshot();
    let error = f.edit(&edit).unwrap_err();
    assert_eq!(error.code, "E_NAVIGATION_STALE_BASE", "{error:?}");
    assert_eq!(f.snapshot(), before);
}

#[test]
fn named_f32_exact_guards_and_replacement_limits() {
    let Some((t, mut f)) = named_live() else { return };
    let (_, select, located) = named_locate(&mut f, 0, "marker");
    let edit = edit_from(&select, &located, "instance", json!({"value": 1.0}));
    f.exec(&t, "state.world.car.marker = -0.0f32;");
    let before = f.snapshot();
    let error = f.edit(&edit).unwrap_err();
    assert_eq!(code(&error), ("E_NAVIGATION_STALE_SELECTION", Some("owner")), "{error:?}");
    assert_eq!(f.snapshot(), before);

    let (_, select, located) = named_locate(&mut f, 0, "marker");
    let edit = edit_from(&select, &located, "instance", json!({"value": 1.0}));
    f.exec(&t, "state.world.car.marker = 0.0f32;");
    let before = f.snapshot();
    assert!(f.edit(&edit).is_err());
    assert_eq!(f.snapshot(), before);

    let (_, select, located) = named_locate(&mut f, 0, "marker");
    for value in [json!(1e100), json!(1e-100), json!("NaN"), json!("Infinity"), json!("-Infinity")] {
        let before = f.snapshot();
        let error = f.edit(&edit_from(&select, &located, "instance", json!({"value": value}))).unwrap_err();
        assert_eq!(code(&error), ("E_EDIT_UNSUPPORTED", Some("value")), "{error:?}");
        assert_eq!(f.snapshot(), before);
    }
    // Exactly halfway between 1.0 and the next f32 rounds to even.
    let result = f.edit(&edit_from(&select, &located, "instance", json!({"value": 1.0000000596046448}))).unwrap();
    assert_eq!(result["value"].as_f64().unwrap(), (1.0000000596046448_f64 as f32) as f64);
    assert_eq!(f.value("world.car.marker").as_f64(), Some(1.0));
    let (_, select, located) = named_locate(&mut f, 0, "marker");
    let result = f.edit(&edit_from(&select, &located, "instance", json!({"value": 0.1}))).unwrap();
    assert_eq!(result["value"].as_f64().unwrap(), (0.1_f64 as f32) as f64);
    let (_, select, located) = named_locate(&mut f, 0, "marker");
    let result = f.edit(&edit_from(&select, &located, "instance", json!({"value": -0.0}))).unwrap();
    assert!(result["value"].as_f64().unwrap().is_sign_negative());
    assert!(f.value("world.car.marker").as_f64().unwrap().is_sign_negative());

    for boundary in ["3.4028234663852886e38f32", "1.401298464324817e-45f32"] {
        f.exec(&t, &format!("state.world.car.marker = {boundary};"));
        let (_, select, located) = named_locate(&mut f, 0, "marker");
        f.edit(&edit_from(&select, &located, "instance", json!({"value": 0.5}))).unwrap();
        assert_eq!(f.value("world.car.marker").as_f64(), Some(0.5));
    }

    for expression in ["1.0f32 / 0.0f32", "-1.0f32 / 0.0f32", "0.0f32 / 0.0f32"] {
        f.exec(&t, &format!("state.world.car.marker = {expression};"));
        let before = f.snapshot();
        let (base, frame) = named_render(&mut f);
        let select = request(&base, &frame, json!({"role": "marker", "object": named_object(0, &base)}));
        let located = f.locate(&select);
        assert_eq!((located["status"].as_str(), located["reason"].as_str()), (Some("unsupported"), Some("value_type")), "{located}");
        assert_eq!(f.snapshot(), before);
    }
}
