use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use sandbox_pick::{Capture, Metadata, Snapshot, semantic::Semantics};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use zorn_cli::client::Client;
use zorn_cli::navigation_index::Base;
use zorn_cli::navigation_resolver;
use zorn_cli::observation_edit::{FrameGate, Session};
use zorn_cli::output::Failure;
use zorn_cli::window_scene::{Bounds, FrameId, FrameSource, Owner, Point};

// Change only after reviewing the renderer's ID and ownership semantics.
const RENDERER_IR: &str = "7d63298e4e65dd4055e870b4165c0db472c4b505ed28262da2eaf5aa207990b2";
const REQUEST_LIMIT: usize = 1 << 20;
const FIELDS: [&str; 10] = ["", "terrain", "house", "tree_a_trunk", "tree_a_crown",
    "tree_b_trunk", "tree_b_crown", "car", "person", "sun"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    op: String,
    base: Option<Base>,
    frame: Option<FrameId>,
    at: Option<Point>,
    #[serde(borrow)]
    request: Option<&'a RawValue>,
    count: Option<u64>,
}

fn error(code: &str, message: impl ToString, details: Value) -> Value {
    json!({"code": code, "message": message.to_string(), "details": details})
}

fn failure(f: Failure) -> Value { error(&f.code, f.message, f.details) }

fn stale(expected: &Base, actual: &Base) -> Value {
    error("E_NAVIGATION_STALE_BASE", "the pinned renderer base changed", json!({"expected": expected, "actual": actual}))
}

fn option_hash(client: &mut Client, target: &str, base: &Base) -> Result<String, Value> {
    let state = client.call("state", json!({"path": "world.car.material_override"})).map_err(failure)?;
    let hash = state["type_hash"].as_str().filter(|h| h.len() == 64)
        .ok_or_else(|| error("E_TRANSPORT", "state reply has no type hash", json!({})))?.to_owned();
    let actual = navigation_resolver::observe(client, target).map_err(failure)?;
    if &actual != base { return Err(stale(base, &actual)); }
    Ok(hash)
}

fn snapshot<'a>(capture: &'a mut Capture, client: &mut Client, base: &Base, frame: &FrameId) -> Result<Option<&'a Snapshot>, Value> {
    let Some(snapshot) = capture.snapshot(frame, base) else { return Ok(None) };
    match client.call("observation_watermark", json!({"base_ir_hash": base.ir_hash, "base_generation": base.generation})) {
        Ok(reply) => match reply["sequence"].as_u64() {
            Some(sequence) if sequence == snapshot.sequence => Ok(Some(snapshot)),
            Some(_) => Ok(None),
            None => Err(error("E_TRANSPORT", "watermark reply has no sequence", json!({}))),
        },
        Err(f) if f.code == "E_NAVIGATION_STALE_SELECTION" && f.details["reason"] == "frame" => Ok(None),
        Err(f) if f.code == "E_UNIT_STALE_BASE" => Err(error("E_NAVIGATION_STALE_BASE", f.message, f.details)),
        Err(f) => Err(failure(f)),
    }
}

fn describe(id: u32, metadata: &Metadata, semantics: &Semantics) -> Option<Value> {
    let (name, mesh, active) = if id == 0 {
        (metadata.names[0].as_str(), "Sky".to_owned(), false)
    } else if (1..=9).contains(&id) {
        let object = metadata.objects.iter().find(|object| object.id == id)?;
        let mesh = serde_json::from_str(object.mesh.get()).ok()?;
        let active = !serde_json::from_str::<Value>(object.material_override.get()).ok()?.is_null();
        (metadata.names[id as usize].as_str(), mesh, active)
    } else {
        let model = metadata.models.iter().find(|model| model.id == id)?;
        (model.name.as_str(), "Model".to_owned(), false)
    };
    let roles = semantics.bind(id, metadata)?.unwrap_or_default().into_iter().map(|binding| {
        let path = match binding.owner.as_ref() {
            Some(Owner::Instance { place, .. }) if (1..=9).contains(&id) =>
                Some(format!("state.world.{}.{}", FIELDS[id as usize], place)),
            Some(Owner::SharedAsset { asset, member, .. }) =>
                Some(format!("state.world.materials.{asset}.{member}")),
            _ => None,
        };
        let is_active = binding.role != "override" || active;
        json!({"role": binding.role, "object": binding.object, "owner": binding.owner,
            "path": path, "active": is_active})
    }).collect::<Vec<_>>();
    Some(json!({"id": id, "name": name, "mesh": mesh, "roles": roles}))
}

fn slot(id: u32) -> Option<usize> {
    if id < 10 { Some(id as usize) }
    else if (1000..1032).contains(&id) { Some((id - 1000) as usize + 10) }
    else { None }
}

fn visible(snapshot: &Snapshot, semantics: &Semantics) -> Option<Vec<Value>> {
    let width = snapshot.size[0] as usize;
    let mut regions: [Option<(Bounds, Point)>; 42] = [None; 42];
    for (index, &id) in snapshot.ids.iter().enumerate() {
        let slot = slot(id)?;
        let point = Point { x: (index % width) as u32, y: (index / width) as u32 };
        match &mut regions[slot] {
            None => regions[slot] = Some((Bounds { x: point.x, y: point.y, width: 1, height: 1 }, point)),
            Some((bounds, _)) => {
                let right = (bounds.x + bounds.width).max(point.x + 1);
                let bottom = (bounds.y + bounds.height).max(point.y + 1);
                bounds.x = bounds.x.min(point.x);
                bounds.y = bounds.y.min(point.y);
                bounds.width = right - bounds.x;
                bounds.height = bottom - bounds.y;
            }
        }
    }
    let mut result = Vec::new();
    for (index, region) in regions.into_iter().enumerate() {
        if let Some((bounds, point)) = region {
            let id = if index < 10 { index as u32 } else { (index - 10) as u32 + 1000 };
            result.push(json!({"object": describe(id, &snapshot.metadata, semantics)?, "region": bounds, "point": point}));
        }
    }
    Some(result)
}

struct App {
    client: Client,
    socket: PathBuf,
    capture: Capture,
    gate: FrameGate,
    target: String,
    base: Base,
    semantics: Semantics,
}

impl App {
    fn start(zorn: &str, project: &str) -> Result<Self, Value> {
        let mut command = Command::new(zorn);
        command.args(["--json", "run", project, "--tick-ms", "16", "--dt", "measured", "--grant", "window", "--detach"])
            .stdout(Stdio::piped()).stderr(Stdio::piped());
        let (gate, host_guard) = FrameGate::channel(&mut command)
            .map_err(|e| error("E_IO", e, json!({})))?;
        let (mut capture, child) = Capture::spawn(&mut command).map_err(|e| error("E_IO", e, json!({})))?;
        drop(host_guard);
        let output = child.wait_with_output().map_err(|e| error("E_IO", e, json!({})))?;
        let reply: Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| error("E_TRANSPORT", e, json!({"stderr": String::from_utf8_lossy(&output.stderr)})))?;
        if !output.status.success() || reply["ok"] != true {
            return Err(reply.get("error").cloned().unwrap_or_else(|| error("E_TRANSPORT", "sandbox failed to start", reply)));
        }
        let socket = PathBuf::from(reply["result"]["socket"].as_str()
            .ok_or_else(|| error("E_TRANSPORT", "run reply has no socket", json!({})))?);
        let mut client = Client::connect(&socket).map_err(failure)?;
        let target = navigation_resolver::target_id(&client).map_err(failure)?;
        let base = navigation_resolver::observe(&mut client, &target).map_err(failure)?;
        if base.ir_hash != RENDERER_IR || base.commit_id.is_some() {
            return Err(error("E_NAVIGATION_STALE_BASE", "the sandbox renderer is not attested", json!({"actual": base})));
        }
        let hash = option_hash(&mut client, &target, &base)?;
        let semantics = Semantics::new(base.clone(), hash);
        capture.reattest(base.clone());
        Ok(Self { client, socket, capture, gate, target, base, semantics })
    }

    fn refresh(&mut self) -> Result<Base, Value> {
        let actual = navigation_resolver::observe(&mut self.client, &self.target).map_err(failure)?;
        if actual.ir_hash != RENDERER_IR || actual.commit_id.is_some() { return Err(stale(&self.base, &actual)); }
        if actual != self.base {
            let hash = option_hash(&mut self.client, &self.target, &actual)?;
            self.semantics = Semantics::new(actual.clone(), hash);
            self.capture.reattest(actual.clone());
            self.base = actual.clone();
        }
        Ok(actual)
    }

    fn pinned(&mut self, expected: &Base) -> Result<(), Value> {
        let actual = self.refresh()?;
        if &actual != expected { return Err(stale(expected, &actual)); }
        Ok(())
    }

    fn frame(&mut self) -> Result<Value, Value> {
        let base = self.refresh()?;
        let semantics = &self.semantics;
        self.capture.collect(&base, |id, metadata| semantics.bind(id, metadata));
        let Some(presented) = self.capture.latest(&base) else { return Ok(json!({"status": "frame_missed"})) };
        if snapshot(&mut self.capture, &mut self.client, &base, &presented.frame)?.is_none() {
            return Ok(json!({"status": "frame_missed"}));
        }
        Ok(json!({"status": "ok", "base": base, "frame": presented.frame,
            "framebuffer": presented.framebuffer, "window_size": presented.window_size,
            "output_size": presented.output_size, "viewport": presented.viewport}))
    }

    fn pick(&mut self, base: &Base, frame: &FrameId, at: Point) -> Result<Value, Value> {
        if frame.window != self.capture.window_id() {
            return Err(error("E_NAVIGATION_DENIED", "the window is not authorized", json!({})));
        }
        self.pinned(base)?;
        let Some(snapshot) = snapshot(&mut self.capture, &mut self.client, base, frame)? else {
            return Ok(json!({"status": "frame_missed"}));
        };
        if at.x >= snapshot.size[0] || at.y >= snapshot.size[1] { return Ok(json!({"status": "outside"})); }
        let id = snapshot.ids[at.y as usize * snapshot.size[0] as usize + at.x as usize];
        let object = describe(id, &snapshot.metadata, &self.semantics)
            .ok_or_else(|| error("E_INTERNAL", "captured object has no valid description", json!({"id": id})))?;
        Ok(json!({"status": "ok", "object": object}))
    }

    fn visible(&mut self, base: &Base, frame: &FrameId) -> Result<Value, Value> {
        if frame.window != self.capture.window_id() {
            return Err(error("E_NAVIGATION_DENIED", "the window is not authorized", json!({})));
        }
        self.pinned(base)?;
        let Some(snapshot) = snapshot(&mut self.capture, &mut self.client, base, frame)? else {
            return Ok(json!({"status": "frame_missed"}));
        };
        let objects = visible(snapshot, &self.semantics)
            .ok_or_else(|| error("E_INTERNAL", "captured frame has invalid object metadata", json!({})))?;
        Ok(json!({"status": "ok", "objects": objects}))
    }

    fn handle(&mut self, request: Request<'_>) -> Result<Value, Value> {
        match (request.op.as_str(), request.base, request.frame, request.at, request.request, request.count) {
            ("frame", None, None, None, None, None) => self.frame(),
            ("pick", Some(base), Some(frame), Some(at), None, None) => self.pick(&base, &frame, at),
            ("visible", Some(base), Some(frame), None, None, None) => self.visible(&base, &frame),
            ("locate", None, None, None, Some(request), None) => {
                let window = self.capture.window_id().to_owned();
                let mut session = Session::new(&mut self.client, &self.semantics.bindings, None).map_err(|e| e.to_json())?;
                session.locate(&mut self.capture, request.get().as_bytes(), |id| id == window).map_err(|e| e.to_json())
            }
            ("edit", None, None, None, Some(request), None) => {
                let window = self.capture.window_id().to_owned();
                let mut session = Session::new(&mut self.client, &self.semantics.bindings, None).map_err(|e| e.to_json())?;
                session.edit(&mut self.capture, &mut self.gate, request.get().as_bytes(), |id| id == window).map_err(|e| e.to_json())
            }
            ("pause", None, None, None, None, None) => self.client.call("pause", json!({})).map_err(failure),
            ("resume", None, None, None, None, None) => self.client.call("resume", json!({})).map_err(failure),
            ("tick", None, None, None, None, Some(count)) if count > 0 => self.client.call("tick", json!({"count": count})).map_err(failure),
            _ => Err(error("E_BAD_REQUEST", "invalid observation request", json!({}))),
        }
    }
}

fn discard_line(input: &mut impl BufRead) -> io::Result<()> {
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() { return Ok(()); }
        let end = chunk.iter().position(|&b| b == b'\n');
        let count = end.map_or(chunk.len(), |i| i + 1);
        input.consume(count);
        if end.is_some() { return Ok(()); }
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: sandbox-observe <zorn> <sandbox.zornproj>");
        std::process::exit(2);
    }
    let mut app = match App::start(&args[1], &args[2]) {
        Ok(app) => app,
        Err(error) => {
            println!("{}", json!({"ready": false, "error": error}));
            std::process::exit(1);
        }
    };
    let stdout = io::stdout();
    let mut out = stdout.lock();
    writeln!(out, "{}", json!({"ready": true, "base": app.base}))?;
    out.flush()?;
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input).take((REQUEST_LIMIT + 2) as u64).read_until(b'\n', &mut line)? == 0 { break; }
        let newline = line.last() == Some(&b'\n');
        let too_large = line.len() - usize::from(newline) > REQUEST_LIMIT;
        if too_large && !newline { discard_line(&mut input)?; }
        let result = if too_large {
            Err(error("E_BAD_REQUEST", "request is too large", json!({})))
        } else {
            match serde_json::from_slice::<Request<'_>>(&line) {
                Ok(request) => app.handle(request),
                Err(e) => Err(error("E_BAD_REQUEST", e, json!({}))),
            }
        };
        let reply = match result {
            Ok(value) => json!({"ok": true, "result": value}),
            Err(error) => json!({"ok": false, "error": error}),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    app.client.call("shutdown", json!({})).map_err(|f| io::Error::other(f.message))?;
    for _ in 0..1000 {
        if !app.socket.exists() { return Ok(()); }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err(io::Error::other("sandbox socket did not close"))
}
