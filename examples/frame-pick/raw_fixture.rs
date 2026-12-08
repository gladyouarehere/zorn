use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{RawFrameEvidence, RawFrameView};
use super::super::{Binding, FrameId, ObjectId, Owner, Point, Presented, WindowPoint};
use crate::client::Client;
use crate::navigation_index::{Base, Def, DefKind, SCHEMA};
use crate::navigation_resolver;
use crate::observation_edit::{self, EditError, FrameGate, MaterialBinding, NamedObjectBinding, OwnerCheck, Session, SpaceBinding, StateBindings};

const TINT: &str = "edfb5a6c3dd5f392a0ffe9faa3a025b44d2e57f6a7bca5064b5fc94b8fea8ac2";

fn command(args: &[&str]) -> Value {
    let output = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
        .arg("--json").args(args).output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!("zorn {args:?}: {}", String::from_utf8_lossy(&output.stderr))
    });
    assert!(output.status.success(), "zorn {args:?}: {reply} {}", String::from_utf8_lossy(&output.stderr));
    reply["result"].clone()
}

struct Host {
    id: String,
    client: Client,
    gate: FrameGate,
    stopped: bool,
}

impl Host {
    fn start() -> (Self, RawFrameView) {
        let (view, peer) = RawFrameView::channel().unwrap();
        let program = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/frame-pick/raw.zorn");
        let fd = peer.as_raw_fd();
        let mut command = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap());
        command.args(["--json", "run", program, "--paused", "--grant", "window", "--detach"])
            .env("ZORN_WINDOW_OBSERVATION_FD", "200")
            .env("ZORN_WINDOW_FRAME_BUDGET", "8388608");
        let (gate, host_endpoint) = FrameGate::channel(&mut command).unwrap();
        // The channel is private to this host and this one raw window.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(fd, 200) < 0 || libc::fcntl(200, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = command.output().unwrap();
        drop(host_endpoint);
        drop(peer);
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!("launch raw host: {}", String::from_utf8_lossy(&output.stderr))
        });
        assert!(output.status.success(), "launch raw host: {reply} {}", String::from_utf8_lossy(&output.stderr));
        let result = &reply["result"];
        let client = Client::connect(Path::new(result["socket"].as_str().unwrap())).unwrap();
        (Self { id: result["id"].as_str().unwrap().into(), client, gate, stopped: false }, view)
    }

    fn setup(&self, size: [u32; 2], phase: u32) {
        command(&["call", &self.id, "setup", &size[0].to_string(), &size[1].to_string(),
            &phase.to_string(), "--deadline-ms", "60000"]);
    }

    fn tick(&mut self) -> i64 {
        self.client.call("tick", json!({"count": 1})).unwrap();
        self.client.call("state", json!({"path": "last"})).unwrap()["value"].as_i64().unwrap()
    }

    fn stop(&mut self) {
        if !self.stopped {
            command(&["stop", &self.id]);
            self.stopped = true;
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
                .args(["--json", "stop", &self.id]).output();
        }
    }
}

fn bindings() -> Vec<Option<Vec<Binding>>> {
    (1..=3).map(|index| Some(vec![Binding {
        object: ObjectId { space: "pieces".into(), index, generation: 1 },
        role: "fill_color".into(),
        owner: Some(Owner::Instance {
            field: Def { kind: DefKind::Field, name: "Piece.tint".into() },
            place: "tint".into(), type_hash: TINT.into(),
        }),
    }])).collect()
}

fn render(size: [u32; 2], phase: u32, base: &Base) -> RawFrameEvidence {
    render_with(size, phase, base, bindings(), 255)
}

fn render_with(size: [u32; 2], phase: u32, base: &Base, bindings: Vec<Option<Vec<Binding>>>, green: u8) -> RawFrameEvidence {
    let [w, h] = size;
    let shift = (phase % 3) * (w / 16);
    let mut ids = Vec::with_capacity((w * h) as usize);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut depth = 0;
            let mut id = 0;
            if x >= w / 2 + shift && x < 7 * w / 8 + shift && y >= h / 3 && y < 2 * h / 3 {
                depth = 30; id = 2;
            }
            if x >= w / 8 && x < 3 * w / 4 && y >= h / 4 && y < 3 * h / 4 && depth < 10 {
                depth = 10; id = 1;
            }
            if x >= 9 * w / 16 + shift && x < 5 * w / 8 + shift
                && y >= 5 * h / 12 && y < 7 * h / 12 && depth < 20 {
                id = 3;
            }
            ids.push(id);
            let pixel = match id {
                1 => [255, 0, 0, 255], 2 => [0, green, 0, 255],
                3 => [255, 255, 0, 255], _ => [0, 0, 0, 255],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    RawFrameEvidence::prepare(size, rgba, ids, bindings, base).unwrap()
}

fn selection(frame: &FrameId, at: Point) -> Value {
    json!({"kind": "property_owners", "frame": frame, "at": at, "role": "fill_color"})
}

fn query(view: &mut RawFrameView, base: &Base, selection: Value) -> Value {
    let allowed = view.window_id().to_owned();
    let request = json!({"schema": SCHEMA, "base": base, "query": selection});
    view.query(&serde_json::to_vec(&request).unwrap(), base, |window| window == allowed).unwrap()
}

fn expect_id(view: &mut RawFrameView, base: &Base, frame: &FrameId, at: Point, id: u32) {
    let answer = query(view, base, selection(frame, at));
    assert_eq!(answer["status"], "ok", "{answer}");
    assert_eq!(answer["items"][0]["object"]["index"], id);
    assert_eq!(answer["items"][0]["owner"]["field"]["name"], "Piece.tint");
}

fn wait_sequence(view: &mut RawFrameView, seq: u64, after: u64) -> Presented {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some((presented, seen)) = view.latest_submission()
            && seen == seq && presented.frame.present > after {
            return presented;
        }
        assert!(Instant::now() < deadline, "no confirmed sequence {seq} after {after}");
        thread::sleep(Duration::from_millis(1));
    }
}

fn oracle(args: &[&str]) {
    assert!(Command::new(std::env::var_os("FRAME_PICK_ORACLE").unwrap())
        .args(args).status().unwrap().success(), "X11 oracle: {args:?}");
}

struct Paused(i32);
impl Paused {
    fn provider() -> Self {
        let pid = std::env::var("FRAME_PICK_PROVIDER").unwrap();
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap();
        let child = children.trim().parse().expect("one raw window");
        assert_eq!(unsafe { libc::kill(child, libc::SIGSTOP) }, 0);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !std::fs::read_to_string(format!("/proc/{child}/status")).unwrap()
            .lines().any(|line| line.starts_with("State:\tT")) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        Self(child)
    }
}
impl Drop for Paused {
    fn drop(&mut self) { unsafe { libc::kill(self.0, libc::SIGCONT); } }
}

fn confirmation_ns(seq: u64) -> u64 {
    let trace = std::fs::read_to_string(std::env::var_os("FRAME_PICK_TRACE").unwrap()).unwrap();
    trace.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| row["stage"] == "window_frame" && row["seq"] == seq)
        .expect("confirmed provider trace")["present_ns"].as_u64().unwrap()
}

fn monotonic_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) }, 0);
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

fn timed_frames(host: &mut Host, view: &mut RawFrameView, base: &Base, evidence: &RawFrameEvidence,
                seq: &mut u64, after: &mut u64, size: [u32; 2]) -> Presented {
    let mut samples = Vec::new();
    let mut last = None;
    for _ in 0..20 {
        assert_eq!(host.tick(), 0);
        *seq += 1;
        assert!(view.record_accepted(*seq, Some(evidence.clone())));
        let frame = wait_sequence(view, *seq, *after);
        *after = frame.frame.present;
        expect_id(view, base, &frame.frame, Point { x: 5 * size[0] / 8, y: size[1] / 2 }, 2);
        let answered = monotonic_ns();
        samples.push(Duration::from_nanos(answered.checked_sub(confirmation_ns(*seq)).unwrap()));
        last = Some(frame);
    }
    samples.sort();
    let p95 = samples[18];
    eprintln!("raw {}x{} confirmation-to-answer p95: {:.3} ms", size[0], size[1], p95.as_secs_f64() * 1000.0);
    assert!(p95 < Duration::from_millis(50), "selection p95 {p95:?}");
    last.unwrap()
}

#[test]
#[ignore = "requires the isolated native X11 display in frame-pick.sh"]
fn native_raw_window_pixel_pick() {
    let (mut host, mut view) = Host::start();
    let inspected = host.client.call("inspect", json!({"brief": true})).unwrap();
    let base = Base { target: view.window_id().into(), generation: inspected["generation"].as_u64().unwrap(),
        ir_hash: inspected["ir_hash"].as_str().unwrap().into(), commit_id: None };
    let pending = FrameId { window: view.window_id().into(), present: 1 };
    assert_eq!(query(&mut view, &base, selection(&pending, Point { x: 1, y: 1 }))["status"], "frame_missed");
    let mut seq = 0;
    let mut after = 0;
    let small = [320, 180];
    host.setup(small, 0);
    let evidence = render(small, 0, &base);
    let first = timed_frames(&mut host, &mut view, &base, &evidence, &mut seq, &mut after, small);
    oracle(&["pixel", "80", "90", "ff0000"]);
    oracle(&["pixel", "200", "90", "00ff00"]);
    expect_id(&mut view, &base, &first.frame, Point { x: 80, y: 90 }, 1);
    let list = query(&mut view, &base, json!({"kind":"visible_objects", "frame":first.frame}));
    assert_eq!(list["total"], 2, "{list}");
    assert!(list["items"].as_array().unwrap().iter().all(|item| item["object"]["index"] != 3));
    assert_eq!(command(&["call", &host.id, "pixel_id", "200", "90"])["value"], 2);
    assert_eq!(command(&["call", &host.id, "pixel_id", "80", "90"])["value"], 1);
    let edit_request = json!({"schema":crate::observation_edit::SCHEMA, "base":base,
        "frame":first.frame, "select":{"role":"fill_color", "at":{"x":200, "y":90}}});
    let edit = crate::observation_edit::select_frame(&mut view, &serde_json::to_vec(&edit_request).unwrap(),
        &base, |_| true).unwrap();
    assert_eq!(edit["status"], "ok");
    assert!(edit["target"]["bounds"].is_null() && edit["target"]["rgba"].is_null());
    // Relative-mode commands and observation requests share the provider loop.
    command(&["exec", &host.id, "assert zorn_window_relative(state.window, false) == 0;"]);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(evidence.clone())));
    let after_mode = wait_sequence(&mut view, seq, after);
    after = after_mode.frame.present;
    expect_id(&mut view, &base, &after_mode.frame, Point { x: 200, y: 90 }, 2);

    // A matching sequence with different submitted pixels cannot claim the frame.
    let wrong = render(small, 1, &base);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(wrong)));
    let mismatch = wait_sequence(&mut view, seq, after);
    after = mismatch.frame.present;
    assert_eq!(query(&mut view, &base, selection(&mismatch.frame, Point { x: 200, y: 90 }))["status"], "frame_missed");
    let mut over = bindings();
    over[0].as_mut().unwrap()[0].role = "x".repeat(32769);
    assert!(RawFrameEvidence::prepare([1, 1], vec![0; 4], vec![1], over, &base).is_none());
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(!view.record_accepted(seq, None));
    let dropped = wait_sequence(&mut view, seq, after);
    after = dropped.frame.present;
    assert_eq!(query(&mut view, &base, selection(&dropped.frame, Point { x: 200, y: 90 }))["status"], "frame_missed");
    oracle(&["pixel", "200", "90", "00ff00"]);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(evidence.clone())));
    after = wait_sequence(&mut view, seq, after).frame.present;

    oracle(&["resize", "640", "360"]);
    let resized = wait_sequence(&mut view, seq, after);
    after = resized.frame.present;
    assert_eq!(resized.map_window_point(Point { x: 400, y: 180 }), WindowPoint::Framebuffer(Point { x: 200, y: 90 }));
    expect_id(&mut view, &base, &resized.frame, Point { x: 200, y: 90 }, 2);
    let other_base = Base { generation: base.generation + 1, ..base.clone() };
    assert_eq!(query(&mut view, &other_base, selection(&resized.frame, Point { x: 200, y: 90 }))["status"], "frame_missed");
    let mut other_frame = resized.frame.clone();
    other_frame.window = "another_window".into();
    let request = json!({"schema":SCHEMA, "base":base, "query":selection(&other_frame, Point { x: 200, y: 90 })});
    let denial = view.query(&serde_json::to_vec(&request).unwrap(), &base, |_| false).unwrap_err();
    assert_eq!(denial.code, "E_NAVIGATION_DENIED");
    assert_eq!(view.query(&serde_json::to_vec(&request).unwrap(), &base, |_| true).unwrap()["status"], "frame_missed");

    let large = [1280, 720];
    host.setup(large, 1);
    oracle(&["resize", "1280", "720"]);
    let evidence = render(large, 1, &base);
    let big = timed_frames(&mut host, &mut view, &base, &evidence, &mut seq, &mut after, large);
    oracle(&["pixel", "800", "360", "00ff00"]);
    assert_eq!(big.map_window_point(Point { x: 800, y: 360 }), WindowPoint::Framebuffer(Point { x: 800, y: 360 }));
    assert_eq!(query(&mut view, &base, selection(&first.frame, Point { x: 200, y: 90 }))["status"], "frame_missed");

    // A stopped provider fills the raw ring; the rejected moving frame must not claim a sequence.
    let paused = Paused::provider();
    let mut queued = 0;
    loop {
        let result = host.tick();
        if result == -11 { break; }
        assert_eq!(result, 0);
        seq += 1;
        assert!(view.record_accepted(seq, Some(evidence.clone())));
        queued += 1;
        assert!(queued <= 32);
    }
    assert!(queued > 0);
    host.setup(large, 2);
    let moved = render(large, 2, &base);
    assert_eq!(host.tick(), -11);
    drop(paused);
    let queued_frame = wait_sequence(&mut view, seq, after);
    after = queued_frame.frame.present;
    expect_id(&mut view, &base, &queued_frame.frame, Point { x: 720, y: 360 }, 2);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(moved)));
    let moving = wait_sequence(&mut view, seq, after);
    after = moving.frame.present;
    expect_id(&mut view, &base, &moving.frame, Point { x: 720, y: 360 }, 1);
    oracle(&["pixel", "720", "360", "ff0000"]);

    // A rolled-back transaction may still display, but carries no published evidence.
    let output = Command::new(std::env::var_os("FRAME_PICK_ZORN").unwrap())
        .args(["--json", "exec", &host.id, "submit(inout state); assert false;"]).output().unwrap();
    assert!(!output.status.success());
    seq += 1;
    assert!(!view.record_accepted(seq, None));
    let trial = wait_sequence(&mut view, seq, after);
    assert_eq!(query(&mut view, &base, selection(&trial.frame, Point { x: 720, y: 360 }))["status"], "frame_missed");
    expect_id(&mut view, &base, &moving.frame, Point { x: 720, y: 360 }, 1);
    host.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while query(&mut view, &base, selection(&moving.frame, Point { x: 720, y: 360 }))["status"] != "frame_missed" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }

    // Losing the private view drops its evidence without interrupting the raw window.
    let (mut host, mut view) = Host::start();
    host.setup(small, 0);
    assert_eq!(unsafe { libc::shutdown(view.socket.as_ref().unwrap().as_raw_fd(), libc::SHUT_RDWR) }, 0);
    assert!(view.latest().is_none());
    let lost = FrameId { window: view.window_id().into(), present: 1 };
    assert_eq!(query(&mut view, &base, selection(&lost, Point { x: 1, y: 1 }))["status"], "frame_missed");
    assert_eq!(host.tick(), 0);
    host.stop();
}

fn guided_bindings(host: &mut Host, base: &Base) -> (Vec<Option<Vec<Binding>>>, StateBindings) {
    let front = host.client.call("state", json!({"path":"front.material_override"})).unwrap();
    let tint = host.client.call("state", json!({"path":"slots[0].tint"})).unwrap();
    let (_, raw) = host.client.call_keeping("state", json!({"path":"shared"}), "value").unwrap();
    let instance = Owner::Instance {
        field: Def { kind: DefKind::Field, name: "Entity.material_override".into() },
        place: "material_override".into(), type_hash: front["type_hash"].as_str().unwrap().into(),
    };
    let material = if front["value"].is_null() {
        Owner::SharedAsset { asset: "shared".into(), revision: observation_edit::material_revision(raw.unwrap().get()), member: "fill".into() }
    } else {
        instance.clone()
    };
    let producer = Owner::Producer { function: Def { kind: DefKind::Function, name: "shade".into() } };
    let named = ObjectId { space: "entities".into(), index: 0, generation: base.generation };
    let slot = ObjectId { space: "slots".into(), index: 0, generation: 1 };
    let hidden = ObjectId { space: "entities".into(), index: 1, generation: base.generation };
    let bind = |object: ObjectId, role: &str, owner: Owner| Binding { object, role: role.into(), owner: Some(owner) };
    let ids = vec![
        Some(vec![
            bind(slot.clone(), "tint", Owner::Instance {
                field: Def { kind: DefKind::Field, name: "Slot.tint".into() },
                place: "tint".into(), type_hash: tint["type_hash"].as_str().unwrap().into(),
            }),
            bind(slot, "producer", producer.clone()),
        ]),
        Some(vec![
            bind(named.clone(), "override", instance),
            bind(named.clone(), "material", material),
            bind(named, "producer", producer.clone()),
        ]),
        Some(vec![bind(hidden, "producer", producer)]),
    ];
    let mut bindings = StateBindings::default();
    bindings.spaces.insert("slots".into(), SpaceBinding { root: "slots".into(), lifetime: "gen".into() });
    bindings.named_spaces.entry("entities".into()).or_default().insert(0, NamedObjectBinding {
        root: "front".into(),
        shared_assets: [("shared".into(), vec![
            OwnerCheck { path: "uses_shared".into(), value: json!(true) },
            OwnerCheck { path: "material_override".into(), value: Value::Null },
        ])].into_iter().collect(),
        producer_roles: [("producer".into(), Def { kind: DefKind::Function, name: "shade".into() })].into_iter().collect(),
    });
    bindings.materials.insert("shared".into(), MaterialBinding { path: "shared".into() });
    (ids, bindings)
}

fn guided_request(base: &Base, frame: &FrameId, role: &str, x: u32) -> Value {
    json!({"schema":observation_edit::SCHEMA, "base":base, "frame":frame,
        "select":{"role":role, "at":{"x":x, "y":90}}})
}

fn guided(
    host: &mut Host, view: &mut RawFrameView, bindings: &StateBindings, request: &Value, edit: bool,
) -> Result<Value, EditError> {
    let mut session = Session::new(&mut host.client, bindings, None).unwrap();
    let bytes = serde_json::to_vec(request).unwrap();
    if edit { session.edit(view, &mut host.gate, &bytes, |_| true) } else { session.locate(view, &bytes, |_| true) }
}

fn guided_edit(request: &Value, located: &Value, scope: &str, change: Value) -> Value {
    let mut edit = request.clone();
    edit["guard"] = located["guard"].clone();
    edit["scope"] = json!(scope);
    edit["change"] = change;
    edit
}

fn raw_state(host: &mut Host, path: &str) -> Value {
    host.client.call("state", json!({"path":path})).unwrap()["value"].clone()
}

#[test]
#[ignore = "requires the isolated native X11 display in frame-pick.sh"]
fn confirmed_raw_point_edits_are_guarded() {
    let (mut host, mut view) = Host::start();
    let target = navigation_resolver::target_id(&host.client).unwrap();
    let base = navigation_resolver::observe(&mut host.client, &target).unwrap();
    let size = [320, 180];
    host.setup(size, 0);
    let (ids, bindings) = guided_bindings(&mut host, &base);
    let evidence = render_with(size, 0, &base, ids, 255);
    assert_eq!(host.tick(), 0);
    assert!(view.record_accepted(1, Some(evidence.clone())));
    let first = wait_sequence(&mut view, 1, 0).frame;
    let list = query(&mut view, &base, json!({"kind":"visible_objects", "frame":first, "at":{"x":200,"y":90}}));
    assert_eq!(list["items"][0]["roles"], json!(["material", "override", "producer"]));

    let mut hidden = guided_request(&base, &first, "producer", 200);
    hidden["select"]["object"] = json!({"space":"entities","index":1,"gen":base.generation});
    assert_eq!(guided(&mut host, &mut view, &bindings, &hidden, false).unwrap()["status"], "no_match");
    let absent = guided_request(&base, &first, "absent", 200);
    assert_eq!(guided(&mut host, &mut view, &bindings, &absent, false).unwrap()["status"], "no_match");
    let slot_producer = guided_request(&base, &first, "producer", 80);
    let refused = guided(&mut host, &mut view, &bindings, &slot_producer, false).unwrap();
    assert_eq!((refused["status"].as_str(), refused["reason"].as_str()), (Some("unsupported"), Some("producer_lifetime")));

    let slot = guided_request(&base, &first, "tint", 80);
    let slot_owner = guided(&mut host, &mut view, &bindings, &slot, false).unwrap();
    let stale_slot = guided_edit(&slot, &slot_owner, "instance", json!({"value":42}));
    command(&["exec", &host.id, "state.slots[0].gen = 0u64;"]);
    let before = raw_state(&mut host, "slots");
    let error = guided(&mut host, &mut view, &bindings, &stale_slot, true).unwrap_err();
    assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("object")));
    assert_eq!(raw_state(&mut host, "slots"), before);
    command(&["exec", &host.id, "state.slots[0].gen = 1u64;"]);

    let shared = guided_request(&base, &first, "material", 200);
    let shared_owner = guided(&mut host, &mut view, &bindings, &shared, false).unwrap();
    assert_eq!((shared_owner["scope"].as_str(), shared_owner["current"]["value"].as_u64()), (Some("shared_asset"), Some(255)));
    let shared_edit = guided_edit(&shared, &shared_owner, "shared_asset", json!({"value":128}));
    for (mutation, restore) in [
        ("state.front.uses_shared = false;", "state.front.uses_shared = true;"),
        ("state.shared.fill = 254u8;", "state.shared.fill = 255u8;"),
    ] {
        command(&["exec", &host.id, mutation]);
        let before = (raw_state(&mut host, "front"), raw_state(&mut host, "shared"));
        let error = guided(&mut host, &mut view, &bindings, &shared_edit, true).unwrap_err();
        assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("owner")));
        assert_eq!((raw_state(&mut host, "front"), raw_state(&mut host, "shared")), before);
        command(&["exec", &host.id, restore]);
    }

    let override_req = guided_request(&base, &first, "override", 200);
    let override_owner = guided(&mut host, &mut view, &bindings, &override_req, false).unwrap();
    assert_eq!(override_owner["scope"], "instance");
    assert!(override_owner["current"]["value"].is_null());
    assert!(override_owner["target"]["bounds"].is_null() && override_owner["target"]["rgba"].is_null());
    assert_eq!(override_owner["guard"]["frame"], json!(first));
    let override_value = json!({"some":{"fill":77,"shine":0}});
    let override_edit = guided_edit(&override_req, &override_owner, "instance", json!({"value":override_value}));
    command(&["exec", &host.id, "state.front.material_override = Some(Material { fill: 12, shine: 0 });"]);
    let before = raw_state(&mut host, "front");
    let error = guided(&mut host, &mut view, &bindings, &override_edit, true).unwrap_err();
    assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("owner")));
    assert_eq!(raw_state(&mut host, "front"), before);
    command(&["exec", &host.id, "state.front.material_override = None;"]);

    let mut seq = 1;
    let mut last = first.clone();
    for _ in 0..8 {
        assert_eq!(host.tick(), 0);
        seq += 1;
        assert!(view.record_accepted(seq, Some(evidence.clone())));
        last = wait_sequence(&mut view, seq, last.present).frame;
    }
    let before = raw_state(&mut host, "front");
    let error = guided(&mut host, &mut view, &bindings, &override_edit, true).unwrap_err();
    assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("frame")));
    assert_eq!(raw_state(&mut host, "front"), before);
    let mut substituted = override_edit.clone();
    substituted["frame"] = json!(last);
    let error = guided(&mut host, &mut view, &bindings, &substituted, true).unwrap_err();
    assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_BAD_REQUEST", Some("guard")));
    let mut unpinned = override_edit.clone();
    unpinned["guard"].as_object_mut().unwrap().remove("frame");
    let error = guided(&mut host, &mut view, &bindings, &unpinned, true).unwrap_err();
    assert_eq!(error.code, "E_BAD_REQUEST");

    let request = guided_request(&base, &last, "override", 200);
    let located = guided(&mut host, &mut view, &bindings, &request, false).unwrap();
    guided(&mut host, &mut view, &bindings, &guided_edit(&request, &located, "instance", json!({"value":override_value})), true).unwrap();
    assert_eq!(raw_state(&mut host, "front.material_override"), override_value);
    host.setup(size, 0);
    let (ids, current_bindings) = guided_bindings(&mut host, &base);
    let evidence = render_with(size, 0, &base, ids, 77);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(evidence)));
    last = wait_sequence(&mut view, seq, last.present).frame;
    oracle(&["pixel", "200", "90", "004d00"]);
    let material_req = guided_request(&base, &last, "material", 200);
    let material_owner = guided(&mut host, &mut view, &current_bindings, &material_req, false).unwrap();
    assert_eq!(material_owner["scope"], "instance", "active override supplies the visible material");
    let request = guided_request(&base, &last, "override", 200);
    let located = guided(&mut host, &mut view, &current_bindings, &request, false).unwrap();
    guided(&mut host, &mut view, &current_bindings, &guided_edit(&request, &located, "instance", json!({"value":null})), true).unwrap();

    host.setup(size, 0);
    let (ids, bindings) = guided_bindings(&mut host, &base);
    let evidence = render_with(size, 0, &base, ids, 255);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(evidence)));
    last = wait_sequence(&mut view, seq, last.present).frame;
    let request = guided_request(&base, &last, "material", 200);
    let located = guided(&mut host, &mut view, &bindings, &request, false).unwrap();
    guided(&mut host, &mut view, &bindings, &guided_edit(&request, &located, "shared_asset", json!({"value":128})), true).unwrap();
    assert_eq!(raw_state(&mut host, "shared.fill"), json!(128));

    host.setup(size, 0);
    let (ids, bindings) = guided_bindings(&mut host, &base);
    let evidence = render_with(size, 0, &base, ids, 128);
    assert_eq!(host.tick(), 0);
    seq += 1;
    assert!(view.record_accepted(seq, Some(evidence)));
    last = wait_sequence(&mut view, seq, last.present).frame;
    oracle(&["pixel", "200", "90", "008000"]);
    let request = guided_request(&base, &last, "producer", 200);
    let mut unbound = bindings.clone();
    unbound.named_spaces.get_mut("entities").unwrap().get_mut(&0).unwrap().producer_roles.clear();
    let refused = guided(&mut host, &mut view, &unbound, &request, false).unwrap();
    assert_eq!((refused["status"].as_str(), refused["reason"].as_str()), (Some("unsupported"), Some("no_producer_binding")));
    let located = guided(&mut host, &mut view, &bindings, &request, false).unwrap();
    assert_eq!(located["scope"], "producer");
    let patch = format!("patch raw_pick base #{} {{ fn shade(value: u8) -> u8 {{ return value - 1u8; }} }}", base.ir_hash);
    let result = guided(&mut host, &mut view, &bindings, &guided_edit(&request, &located, "producer", json!({"patch":patch})), true).unwrap();
    assert_eq!(result["generation"], json!(base.generation + 1));
    let before = raw_state(&mut host, "shared");
    let error = guided(&mut host, &mut view, &bindings, &guided_edit(&request, &located, "producer", json!({"patch":""})), true).unwrap_err();
    assert_eq!(error.code, "E_NAVIGATION_STALE_BASE");
    assert_eq!(raw_state(&mut host, "shared"), before);
    host.setup(size, 0);
    assert_eq!(host.tick(), 0);
    oracle(&["pixel", "200", "90", "007f00"]);
    host.stop();
}
