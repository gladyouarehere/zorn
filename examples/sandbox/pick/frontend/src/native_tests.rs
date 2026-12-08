use super::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use serde_json::{json, Value};
use zorn_cli::client::Client;
use zorn_cli::navigation_resolver;
use std::os::unix::fs::PermissionsExt;
use zorn_cli::navigation_index::{Def, DefKind};
use zorn_cli::observation_edit::{FrameGate, MaterialBinding, NamedObjectBinding, OwnerCheck, Session, StateBindings, material_revision, SCHEMA};
use zorn_cli::window_scene::{ObjectId, Owner};

struct Host(String);
impl Host {
    fn command(&self, args: &[&str]) -> Value {
        let output = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
            .args(["--json"]).arg(args[0]).arg(&self.0).args(&args[1..]).output().unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success() && reply["ok"] == true, "{reply} {}", String::from_utf8_lossy(&output.stderr));
        reply["result"].clone()
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
            .args(["--json", "stop", &self.0]).output();
    }
}

struct Stopped(i32);
impl Stopped {
    fn provider() -> Self {
        let output = Command::new("pgrep").args(["-P", &std::env::var("FRAME_PICK_PROVIDER").unwrap()]).output().unwrap();
        let pid = String::from_utf8(output.stdout).unwrap().lines().next().unwrap().parse().unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        Self(pid)
    }
}
impl Drop for Stopped {
    fn drop(&mut self) { unsafe { libc::kill(self.0, libc::SIGCONT); } }
}

fn confirmed(capture: &mut Capture, base: &Base, after: u64, size: [u32; 2]) -> (FrameId, Snapshot) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        capture.collect(base, |_, _| Some(None));
        if let Some(frame) = capture.latest(base) {
            if let Some(snapshot) = capture.snapshot(&frame.frame, base) {
                if snapshot.sequence > after && snapshot.size == size { return (frame.frame, snapshot.clone()); }
            }
        }
        if Instant::now() >= deadline {
            let mut header = [0; HEADER];
            let header_result = capture.mailbox.read_exact_at(&mut header, 0);
            panic!("no matching sandbox capture after {after}, size {size:?}; mailbox {header_result:?}, ready {}, sequence {}, collected {}, provider {:?}",
                u32_at(&header, 8), u64_at(&header, 24), capture.last_sequence, capture.view.latest_submission());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn provider_after(capture: &mut Capture, after: u64) -> (Presented, u64) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some((frame, seq)) = capture.view.latest_submission() {
            if seq > after { return (frame, seq); }
        }
        assert!(Instant::now() < deadline, "provider did not confirm a submission after {after}");
        thread::sleep(Duration::from_millis(10));
    }
}
fn oracle(args: &[&str]) {
    let status = Command::new(std::env::var_os("FRAME_PICK_ORACLE").unwrap()).args(args).status().unwrap();
    assert!(status.success(), "X11 oracle: {args:?}");
}
fn pixel(frame: &Snapshot, index: usize, color: u32) {
    let p = &frame.rgba[index * 4..index * 4 + 4];
    match color {
        7 => assert!(p[0] > 0 && p[1] == 0 && p[2] == 0, "car is not red: {p:?}"),
        8 => assert!(p[2] > 0 && p[0] == 0 && p[1] == 0, "person is not blue: {p:?}"),
        _ => unreachable!(),
    }
    let rgb = format!("{:02x}{:02x}{:02x}", p[0], p[1], p[2]);
    oracle(&["pixel", &(index % frame.size[0] as usize).to_string(), &(index / frame.size[0] as usize).to_string(), &rgb]);
}

#[test]
#[ignore = "requires the isolated native X11 provider in sandbox-frame-association.sh"]
fn sandbox_confirmed_frames_and_occlusion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut command = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap());
    command.args(["--json", "run"]).arg(root.join("sandbox.zornproj"))
        .args(["--paused", "--tick-ms", "100", "--grant", "window", "--detach"])
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut capture, child) = Capture::spawn(&mut command).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let host = Host(reply["result"]["id"].as_str().unwrap().into());
    let mut client = Client::connect(Path::new(reply["result"]["socket"].as_str().unwrap())).unwrap();
    let inspect = client.call("inspect", json!({"brief":true})).unwrap();
    let base = Base { target: navigation_resolver::target_id(&client).unwrap(),
        generation: inspect["generation"].as_u64().unwrap(),
        ir_hash: inspect["ir_hash"].as_str().unwrap().into(), commit_id: None };
    capture.reattest(base.clone());
    host.command(&["exec", "state.world.car.speed = 0.0; state.world.person.speed = 0.0; state.world.car.path.radius = 0.0; state.world.person.path.radius = 0.0; state.world.car.path.center.x = 1.8; state.world.car.path.center.z = -3.0; state.world.person.path.center.x = -20.0; state.world.car.material_override = Some(material(1.0, 0.0, 0.0, 0.0)); state.world.person.material_override = Some(material(0.0, 0.0, 1.0, 0.0));"]);
    host.command(&["tick", "1"]);
    let (old_frame, old) = confirmed(&mut capture, &base, 0, [320, 180]);
    let car = old.ids.iter().position(|id| *id == 7).expect("visible car");
    pixel(&old, car, 7);
    assert!(old.ids.contains(&0));
    assert_eq!(old.metadata.names[0], "sky");
    let old_name = old.metadata.names[7].clone();
    let old_shared = zorn_cli::client::raw_field(old.metadata.materials.get(), &["car"]).unwrap().unwrap();
    let (_, live_shared) = client.call_keeping("state", json!({"path":"world.materials.car"}), "value").unwrap();
    assert_eq!(old_shared.get(), live_shared.unwrap().get());
    let car_object = old.metadata.objects.iter().find(|object| object.id == 7).unwrap();
    assert_eq!(car_object.material.get(), "\"Car\"");
    let old_override: Value = serde_json::from_str(car_object.material_override.get()).unwrap();
    assert_eq!(old_override["some"]["base_color"]["x"].as_f64(), Some(1.0));
    host.command(&["exec", "state.world.car.name = string_from(\"changed\"); state.world.materials.car.base_color = vec(0.5, 0.2, 0.1); state.world.person.path.center.x = 1.8; state.world.person.path.center.z = -1.0; state.world.person.transform.position.y = 0.1; state.world.person.transform.scale = vec(4.0, 4.0, 4.0);"]);
    host.command(&["tick", "1"]);
    let (covered_frame, covered) = confirmed(&mut capture, &base, old.sequence, [320, 180]);
    let point = old.ids.iter().zip(&covered.ids).position(|(a, b)| *a == 7 && *b == 8).expect("person occludes car");
    pixel(&covered, point, 8);
    assert_eq!(old.metadata.names[7], old_name);
    assert_eq!(covered.metadata.names[7], "changed");
    let new_shared = zorn_cli::client::raw_field(covered.metadata.materials.get(), &["car"]).unwrap().unwrap();
    let (_, live_shared) = client.call_keeping("state", json!({"path":"world.materials.car"}), "value").unwrap();
    assert_eq!(new_shared.get(), live_shared.unwrap().get());
    assert_ne!(old_shared.get(), new_shared.get());
    assert_eq!(capture.snapshot(&old_frame, &base).unwrap().ids[point], 7);
    let mut wrong = base.clone(); wrong.generation += 1;
    assert!(capture.snapshot(&covered_frame, &wrong).is_none());
    assert!(capture.snapshot(&covered_frame, &base).is_none());
    capture.reattest(base.clone());
    oracle(&["resize", "1280", "720"]);
    host.command(&["exec", "state.render_width = 1280; state.render_height = 720;"]);
    host.command(&["tick", "1"]);
    let (_large_frame, large) = confirmed(&mut capture, &base, covered.sequence, [1280, 720]);
    assert_eq!(large.ids.len(), 1280 * 720);
    assert!(large.ids.contains(&0));
    let large_person = large.ids.iter().position(|id| *id == 8).expect("large visible person");
    pixel(&large, large_person, 8);
    host.command(&["resume"]);
    let (_, moving) = confirmed(&mut capture, &base, large.sequence, [1280, 720]);
    assert!(moving.sequence > large.sequence);
    host.command(&["pause"]);
    host.command(&["exec", "state.render_width = 320; state.render_height = 180;"]);
    host.command(&["tick", "1"]);
    let (_, small) = confirmed(&mut capture, &base, moving.sequence, [320, 180]);
    let mut unknown = old_frame.clone();
    unknown.window = "unknown-window".into();
    assert!(matches!(capture.lookup(&unknown, &base), Lookup::Missed));

    // A busy reader drops a handoff without attributing the submitted frame.
    let held = Lock::acquire(capture.mailbox.as_raw_fd()).unwrap();
    host.command(&["tick", "1"]);
    drop(held);
    let lost = provider_after(&mut capture, small.sequence);
    assert!(!capture.collect(&base, |_, _| Some(None)));
    assert!(matches!(capture.lookup(&lost.0.frame, &base), Lookup::Missed));
    host.command(&["tick", "1"]);
    let (_, small) = confirmed(&mut capture, &base, lost.1, [320, 180]);

    // Oversized names discard evidence but must not prevent presentation.
    let oversized = format!("state.world.car.name = string_from(\"{}\");", "x".repeat(16384));
    host.command(&["exec", &oversized]);
    let before = host.command(&["state", "--path", "frames"])["value"].as_u64().unwrap();
    host.command(&["tick", "1"]);
    assert_eq!(host.command(&["state", "--path", "frames"])["value"].as_u64().unwrap(), before + 1);
    let oversized_frame = provider_after(&mut capture, small.sequence);
    assert!(!capture.collect(&base, |_, _| Some(None)));
    assert!(matches!(capture.lookup(&oversized_frame.0.frame, &base), Lookup::Missed));
    host.command(&["exec", "state.world.car.name = string_from(\"restored\");"]);
    host.command(&["tick", "1"]);
    let (_, small) = confirmed(&mut capture, &base, oversized_frame.1, [320, 180]);

    let stopped = Stopped::provider();
    host.command(&["tick", "40"]);
    let accepted = host.command(&["state", "--path", "frames"])["value"].as_u64().unwrap();
    assert!(capture.collect(&base, |_, _| Some(None)));
    let queued_sequence = capture.last_sequence;
    assert!(queued_sequence > small.sequence);
    host.command(&["tick", "1"]);
    assert_eq!(host.command(&["state", "--path", "frames"])["value"].as_u64().unwrap(), accepted);
    assert!(!capture.collect(&base, |_, _| Some(None)));
    assert_eq!(capture.last_sequence, queued_sequence);
    drop(stopped);
    let (_, queued) = confirmed(&mut capture, &base, small.sequence, [320, 180]);
    assert_eq!(queued.sequence, queued_sequence);

    let failed = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
        .args(["--json", "exec", &host.0, "present_frame(inout state); assert false;"]).output().unwrap();
    assert!(!failed.status.success());
    let trial = provider_after(&mut capture, queued.sequence);
    assert!(!capture.collect(&base, |_, _| Some(None)));
    assert!(matches!(capture.lookup(&trial.0.frame, &base), Lookup::Missed));
    assert!(capture.latest(&base).is_none_or(|frame| frame.frame != trial.0.frame));
    host.command(&["tick", "1"]);
    let (last_frame, last) = confirmed(&mut capture, &base, trial.1, [320, 180]);
    assert!(last.sequence > trial.1);
    let control = std::env::var_os("FRAME_PICK_CONTROL").unwrap();
    let display = std::env::var("FRAME_PICK_XVFB").unwrap();
    let found = Command::new(&control).args([&display, "find"]).output().unwrap();
    assert!(found.status.success());
    let window = String::from_utf8(found.stdout).unwrap();
    assert!(Command::new(&control).args([&display, "close", window.trim()]).status().unwrap().success());
    for _ in 0..20 {
        host.command(&["tick", "1"]);
        if host.command(&["state", "--path", "closed"])["value"] == true { break; }
    }
    assert_eq!(host.command(&["state", "--path", "closed"])["value"], true);
    assert!(capture.snapshot(&last_frame, &base).is_none());
    drop(host);
    assert!(capture.snapshot(&last_frame, &base).is_none());
}

fn bound_confirmed(capture: &mut Capture, base: &Base, after: u64, binding: &Binding) -> (FrameId, Snapshot) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        capture.collect(base, |id, _| Some((id == 7).then(|| vec![binding.clone()])));
        if let Some(frame) = capture.latest(base) {
            if let Some(snapshot) = capture.snapshot(&frame.frame, base) {
                if snapshot.sequence > after { return (frame.frame, snapshot.clone()); }
            }
        }
        assert!(Instant::now() < deadline, "no bound sandbox frame after {after}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn speed_edit(session: &mut Session<'_>, capture: &mut Capture, base: &Base,
              frame: &FrameId, snapshot: &Snapshot, value: f32) -> Vec<u8> {
    let point = snapshot.ids.iter().position(|id| *id == 7).expect("visible car");
    let mut request = json!({
        "schema": SCHEMA, "base": base, "frame": frame,
        "select": {"role": "speed", "at": {
            "x": point % snapshot.size[0] as usize, "y": point / snapshot.size[0] as usize
        }}
    });
    let located = session.locate(capture, &serde_json::to_vec(&request).unwrap(), |_| true).unwrap();
    assert_eq!(located["status"], "ok", "{located}");
    request["guard"] = located["guard"].clone();
    request["scope"] = json!("instance");
    request["change"] = json!({"value": value});
    serde_json::to_vec(&request).unwrap()
}

fn watermark(client: &mut Client, base: &Base) -> u64 {
    client.call("observation_watermark", json!({
        "base_ir_hash": base.ir_hash, "base_generation": base.generation
    })).unwrap()["sequence"].as_u64().unwrap()
}

fn stale_edit(session: &mut Session<'_>, capture: &mut Capture, gate: &mut FrameGate, request: &[u8]) {
    let error = session.edit(capture, gate, request, |_| true).unwrap_err();
    assert_eq!(error.code, "E_NAVIGATION_STALE_SELECTION", "{error:?}");
    assert_eq!(error.details["reason"], "frame");
}

#[test]
#[ignore = "requires the isolated native X11 provider in sandbox-frame-association.sh"]
fn sandbox_last_accepted_guard_at_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut command = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap());
    command.args(["--json", "run"]).arg(root.join("sandbox.zornproj"))
        .args(["--paused", "--tick-ms", "100", "--grant", "window", "--detach"])
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut gate, endpoint) = FrameGate::channel(&mut command).unwrap();
    let (mut capture, child) = Capture::spawn(&mut command).unwrap();
    drop(endpoint);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let host = Host(reply["result"]["id"].as_str().unwrap().into());
    let socket = Path::new(reply["result"]["socket"].as_str().unwrap());
    let mut client = Client::connect(socket).unwrap();
    let mut observer = Client::connect(socket).unwrap();
    let inspect = client.call("inspect", json!({"brief": true})).unwrap();
    let base = Base { target: navigation_resolver::target_id(&client).unwrap(),
        generation: inspect["generation"].as_u64().unwrap(),
        ir_hash: inspect["ir_hash"].as_str().unwrap().into(), commit_id: None };
    capture.reattest(base.clone());
    host.command(&["exec", "state.world.car.speed = 0.0; state.world.person.speed = 0.0; state.world.car.path.radius = 0.0; state.world.person.path.radius = 0.0; state.world.car.path.center.x = 1.8; state.world.car.path.center.z = -3.0; state.world.person.path.center.x = -20.0;"]);
    let type_hash = observer.call("state", json!({"path": "world.car.speed"})).unwrap()["type_hash"].as_str().unwrap().to_string();
    let binding = Binding {
        object: ObjectId { space: "entities".into(), index: 7, generation: base.generation },
        role: "speed".into(),
        owner: Some(Owner::Instance {
            field: Def { kind: DefKind::Field, name: "Entity.speed".into() },
            place: "speed".into(), type_hash,
        }),
    };
    let mut bindings = StateBindings::default();
    bindings.named_spaces.entry("entities".into()).or_default().insert(7, NamedObjectBinding {
        root: "world.car".into(), shared_assets: Default::default(), producer_roles: Default::default(),
    });
    let temp = std::path::PathBuf::from(std::env::var_os("E2E_TMP").unwrap());
    let store = temp.join("sandbox-guard-nav");
    let mut session = Session::new(&mut client, &bindings, Some(store)).unwrap();

    host.command(&["tick", "1"]);
    let (_, first) = bound_confirmed(&mut capture, &base, 0, &binding);
    let stopped = Stopped::provider();
    host.command(&["tick", "40"]);
    let queued = watermark(&mut observer, &base);
    assert!(queued > first.sequence);
    assert!(capture.collect(&base, |id, _| Some((id == 7).then(|| vec![binding.clone()]))));
    host.command(&["tick", "1"]);
    assert_eq!(watermark(&mut observer, &base), queued, "EAGAIN must not advance the watermark");
    drop(stopped);
    let (frame, snapshot) = bound_confirmed(&mut capture, &base, first.sequence, &binding);
    assert_eq!(snapshot.sequence, queued);
    let edit = speed_edit(&mut session, &mut capture, &base, &frame, &snapshot, 0.125);
    session.edit(&mut capture, &mut gate, &edit, |_| true).unwrap();

    host.command(&["tick", "1"]);
    let (frame, snapshot) = bound_confirmed(&mut capture, &base, queued, &binding);
    let edit = speed_edit(&mut session, &mut capture, &base, &frame, &snapshot, 0.5);
    let stopped = Stopped::provider();
    let held = Lock::acquire(capture.mailbox.as_raw_fd()).unwrap();
    host.command(&["tick", "1"]);
    let lost = watermark(&mut observer, &base);
    assert!(lost > snapshot.sequence, "accepted before provider confirmation");
    drop(held);
    drop(stopped);
    assert!(!capture.collect(&base, |_, _| Some(None)), "contended capture must be dropped");
    assert!(matches!(capture.lookup(&frame, &base), Lookup::Found(_)));
    stale_edit(&mut session, &mut capture, &mut gate, &edit);
    assert_eq!(observer.call("state", json!({"path": "world.car.speed"})).unwrap()["value"], json!(0.125));

    host.command(&["tick", "1"]);
    let (frame, snapshot) = bound_confirmed(&mut capture, &base, lost, &binding);
    let edit = speed_edit(&mut session, &mut capture, &base, &frame, &snapshot, 0.5);
    let wrapper = temp.join("sandbox-guard-cc");
    let marker = wrapper.with_extension("json");
    std::fs::write(&wrapper, "#!/bin/sh\ncase \" $* \" in *\" generated.c \"*) \"$FRAME_PICK_ZORN\" --json tick \"$FRAME_PICK_GUARD_HOST\" 1 >\"$FRAME_PICK_GUARD_MARKER\" || exit 1;; esac\nexec cc \"$@\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let old_cc = std::env::var_os("CC");
    std::env::set_var("CC", &wrapper);
    std::env::set_var("FRAME_PICK_GUARD_HOST", &host.0);
    std::env::set_var("FRAME_PICK_GUARD_MARKER", &marker);
    let held = Lock::acquire(capture.mailbox.as_raw_fd()).unwrap();
    let result = session.edit(&mut capture, &mut gate, &edit, |_| true);
    drop(held);
    match old_cc { Some(cc) => std::env::set_var("CC", cc), None => std::env::remove_var("CC") }
    std::env::remove_var("FRAME_PICK_GUARD_HOST");
    std::env::remove_var("FRAME_PICK_GUARD_MARKER");
    let tick: Value = serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap();
    assert_eq!(tick["ok"], true, "{tick}");
    std::fs::remove_file(wrapper).unwrap();
    std::fs::remove_file(marker).unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.code, "E_NAVIGATION_STALE_SELECTION", "{error:?}");
    assert_eq!(error.details["reason"], "frame");
    let during_compile = watermark(&mut observer, &base);
    assert!(during_compile > snapshot.sequence);
    assert_eq!(observer.call("state", json!({"path": "world.car.speed"})).unwrap()["value"], json!(0.125));

    host.command(&["tick", "1"]);
    let (frame, snapshot) = bound_confirmed(&mut capture, &base, during_compile, &binding);
    let edit = speed_edit(&mut session, &mut capture, &base, &frame, &snapshot, 0.5);
    let oversized = format!("state.world.car.name = string_from(\"{}\");", "x".repeat(16384));
    host.command(&["exec", &oversized]);
    host.command(&["tick", "1"]);
    let oversized_sequence = watermark(&mut observer, &base);
    assert!(oversized_sequence > snapshot.sequence);
    assert!(!capture.collect(&base, |_, _| Some(None)));
    stale_edit(&mut session, &mut capture, &mut gate, &edit);

    host.command(&["exec", "state.world.car.name = string_from(\"restored\");"]);
    host.command(&["tick", "1"]);
    let (frame, snapshot) = bound_confirmed(&mut capture, &base, oversized_sequence, &binding);
    let edit = speed_edit(&mut session, &mut capture, &base, &frame, &snapshot, 0.5);
    let failed = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
        .args(["--json", "exec", &host.0, "present_frame(inout state); assert false;"]).output().unwrap();
    assert!(!failed.status.success());
    assert!(watermark(&mut observer, &base) > snapshot.sequence, "rolled-back sends still count");
    stale_edit(&mut session, &mut capture, &mut gate, &edit);
    assert_eq!(observer.call("state", json!({"path": "world.car.speed"})).unwrap()["value"], json!(0.125));
}

fn bound_capture(capture: &mut Capture, base: &Base, after: u64, type_hash: &str) -> (FrameId, Snapshot) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        capture.collect(base, |id, metadata| {
            let object = ObjectId { space: "world".into(), index: id, generation: base.generation };
            let owner = match id {
                7 => Some(("car_override", Owner::Instance {
                    field: Def { kind: DefKind::Field, name: "Entity.material_override".into() },
                    place: "material_override".into(), type_hash: type_hash.into(),
                })),
                3 | 5 => {
                    let entity = metadata.objects.iter().find(|o| o.id == id)?;
                    if entity.material.get() != "\"Trunk\"" || entity.material_override.get() != "null" { return None; }
                    let raw = zorn_cli::client::raw_field(metadata.materials.get(), &["trunk"]).ok()??;
                    Some(("trunk", Owner::SharedAsset { asset: "trunk".into(),
                        revision: material_revision(raw.get()), member: "base_color".into() }))
                }
                9 => Some(("sun", Owner::Producer { function: Def { kind: DefKind::Function, name: "surface".into() } })),
                _ => None,
            };
            Some(owner.map(|(role, owner)| vec![Binding { object, role: role.into(), owner: Some(owner) }]))
        });
        if let Some(frame) = capture.latest(base) {
            if let Some(snapshot) = capture.snapshot(&frame.frame, base) {
                if snapshot.sequence > after { return (frame.frame, snapshot.clone()); }
            }
        }
        assert!(Instant::now() < deadline, "confirmed bound capture missing after {after}; collected {}", capture.last_sequence);
        thread::sleep(Duration::from_millis(10));
    }
}

fn selection(base: &Base, frame: &FrameId, snapshot: &Snapshot, id: u32, role: &str) -> Value {
    let index = snapshot.ids.iter().position(|&pixel| pixel == id).unwrap_or_else(|| panic!("ID {id} not visible"));
    json!({"schema": SCHEMA, "base": base, "frame": frame,
        "select": {"role": role, "at": {"x": index % snapshot.size[0] as usize, "y": index / snapshot.size[0] as usize}}})
}

fn locate(session: &mut Session, capture: &mut Capture, request: &Value) -> Value {
    let result = session.locate(capture, &serde_json::to_vec(request).unwrap(), |_| true).unwrap();
    assert_eq!(result["status"], "ok", "{result}");
    result
}

fn edit_request(request: &Value, located: &Value, scope: &str, change: Value) -> Value {
    let mut edit = request.clone();
    edit["guard"] = located["guard"].clone();
    edit["scope"] = json!(scope);
    edit["change"] = change;
    edit
}

#[test]
#[ignore = "requires the isolated native X11 provider in sandbox-frame-association.sh"]
fn sandbox_guarded_observation_edits() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let project = root.join("sandbox.zornproj");
    let expected_hash = "7d63298e4e65dd4055e870b4165c0db472c4b505ed28262da2eaf5aa207990b2";
    let mut command = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap());
    command.args(["--json", "run"]).arg(&project)
        .args(["--paused", "--tick-ms", "100", "--grant", "window", "--detach"])
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut gate, endpoint) = FrameGate::channel(&mut command).unwrap();
    let (mut capture, child) = Capture::spawn(&mut command).unwrap();
    drop(endpoint);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let host = Host(reply["result"]["id"].as_str().unwrap().into());
    let socket = Path::new(reply["result"]["socket"].as_str().unwrap());
    let mut client = Client::connect(socket).unwrap();
    let target = navigation_resolver::target_id(&client).unwrap();
    let base = navigation_resolver::observe(&mut client, &target).unwrap();
    assert_eq!(base.ir_hash, expected_hash);
    assert_eq!(base.generation, 1);
    assert_eq!(base.commit_id, None);
    capture.reattest(base.clone());
    host.command(&["exec", "state.world.car.speed = 0.0; state.world.person.speed = 0.0; state.world.sun.speed = 0.0; state.world.car.path.radius = 0.0; state.world.car.path.center.x = 1.8; state.world.car.path.center.z = -3.0; state.world.person.path.center.x = -20.0; state.world.car.material_override = Some(material(1.0, 0.0, 0.0, 0.0));"]);
    let car_state = client.call("state", json!({"path":"world.car.material_override"})).unwrap();
    let type_hash = car_state["type_hash"].as_str().unwrap().to_string();
    let mut bindings = StateBindings::default();
    bindings.materials.insert("trunk".into(), MaterialBinding { path: "world.materials.trunk".into() });
    for (id, name) in [(3, "tree_a_trunk"), (5, "tree_b_trunk"), (7, "car"), (9, "sun")] {
        let mut binding = NamedObjectBinding { root: format!("world.{name}"), shared_assets: Default::default(), producer_roles: Default::default() };
        if id == 3 || id == 5 {
            binding.shared_assets.insert("trunk".into(), vec![
                OwnerCheck { path: "material".into(), value: json!("Trunk") },
                OwnerCheck { path: "material_override".into(), value: Value::Null },
            ]);
        }
        if id == 9 { binding.producer_roles.insert("sun".into(), Def { kind: DefKind::Function, name: "surface".into() }); }
        bindings.named_spaces.entry("world".into()).or_default().insert(id, binding);
    }
    let mut session_client = Client::connect(socket).unwrap();
    let mut session = Session::new(&mut session_client, &bindings, None).unwrap();
    host.command(&["tick", "1"]);
    let (frame, snap) = bound_capture(&mut capture, &base, 0, &type_hash);
    let request = selection(&base, &frame, &snap, 7, "car_override");
    let located = locate(&mut session, &mut capture, &request);
    let person_before = host.command(&["state", "--path", "world.person.material_override"])["value"].clone();
    let material_before = host.command(&["state", "--path", "world.materials.car"])["value"].clone();
    let value = json!({"some":{"base_color":{"x":0,"y":1,"z":0},"emissive":0}});
    let edit = edit_request(&request, &located, "instance", json!({"value":value}));
    session.edit(&mut capture, &mut gate, &serde_json::to_vec(&edit).unwrap(), |_| true).unwrap();
    assert_eq!(host.command(&["state", "--path", "world.car.material_override"])["value"], value);
    assert_eq!(host.command(&["state", "--path", "world.person.material_override"])["value"], person_before);
    assert_eq!(host.command(&["state", "--path", "world.materials.car"])["value"], material_before);
    host.command(&["tick", "1"]);
    let (frame, snap) = bound_capture(&mut capture, &base, snap.sequence, &type_hash);
    let trunk_id = [3, 5].into_iter().find(|id| snap.ids.contains(id)).expect("visible trunk");
    let request = selection(&base, &frame, &snap, trunk_id, "trunk");
    let located = locate(&mut session, &mut capture, &request);
    let affected = located["affected"].as_array().unwrap();
    for id in [3, 5] { assert!(affected.iter().any(|o| o["index"] == id), "{located}"); }
    let value = json!({"x":0.125,"y":0.25,"z":0.5});
    let edit = edit_request(&request, &located, "shared_asset", json!({"value":value}));
    session.edit(&mut capture, &mut gate, &serde_json::to_vec(&edit).unwrap(), |_| true).unwrap();
    assert_eq!(host.command(&["state", "--path", "world.materials.trunk.base_color"])["value"], value);
    for name in ["tree_a_trunk", "tree_b_trunk"] {
        assert_eq!(host.command(&["state", "--path", &format!("world.{name}.material")])["value"], "Trunk");
        assert_eq!(host.command(&["state", "--path", &format!("world.{name}.material_override")])["value"], Value::Null);
    }
    host.command(&["exec", "state.camera.pitch = -0.55;"]);
    host.command(&["tick", "1"]);
    let (frame, snap) = bound_capture(&mut capture, &base, snap.sequence, &type_hash);
    let request = selection(&base, &frame, &snap, 9, "sun");
    let located = locate(&mut session, &mut capture, &request);
    let patch = std::fs::read_to_string(root.join("edits/03-sun.patch.zorn")).unwrap().replace("{{ir_hash}}", &base.ir_hash);
    let stale = edit_request(&request, &located, "producer", json!({"patch":patch}));
    host.command(&["tick", "1"]);
    let (_, newer) = bound_capture(&mut capture, &base, snap.sequence, &type_hash);
    let error = session.edit(&mut capture, &mut gate, &serde_json::to_vec(&stale).unwrap(), |_| true).unwrap_err();
    assert_eq!((&*error.code, error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("frame")));
    assert_eq!(session.base().unwrap(), base);
    let (frame, snap) = (capture.latest(&base).unwrap().frame, newer);
    let request = selection(&base, &frame, &snap, 9, "sun");
    let located = locate(&mut session, &mut capture, &request);
    let edit = edit_request(&request, &located, "producer", json!({"patch":patch}));
    session.edit(&mut capture, &mut gate, &serde_json::to_vec(&edit).unwrap(), |_| true).unwrap();
    let patched_base = session.base().unwrap();
    assert_ne!(patched_base.ir_hash, base.ir_hash);
    capture.reattest(patched_base.clone());
    host.command(&["tick", "1"]);
    let (frame, snap) = bound_capture(&mut capture, &patched_base, snap.sequence, &type_hash);
    let request = selection(&patched_base, &frame, &snap, 9, "sun");
    let located = locate(&mut session, &mut capture, &request);
    let patch = patch.replace(&base.ir_hash, &patched_base.ir_hash);
    let edit = edit_request(&request, &located, "producer", json!({"patch":patch}));
    let control = std::env::var_os("FRAME_PICK_CONTROL").unwrap();
    let display = std::env::var("FRAME_PICK_XVFB").unwrap();
    let found = Command::new(&control).args([&display, "find"]).output().unwrap();
    assert!(found.status.success());
    let window = String::from_utf8(found.stdout).unwrap();
    assert!(Command::new(&control).args([&display, "close", window.trim()]).status().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.command(&["state", "--path", "closed"])["value"] != true {
        assert!(Instant::now() < deadline, "window did not close");
        host.command(&["tick", "1"]);
    }
    let error = session.edit(&mut capture, &mut gate, &serde_json::to_vec(&edit).unwrap(), |_| true).unwrap_err();
    assert_eq!((&*error.code, error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("frame")));
    assert_eq!(session.base().unwrap(), patched_base);
}
