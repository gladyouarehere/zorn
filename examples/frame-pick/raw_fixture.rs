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
        drop(peer);
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!("launch raw host: {}", String::from_utf8_lossy(&output.stderr))
        });
        assert!(output.status.success(), "launch raw host: {reply} {}", String::from_utf8_lossy(&output.stderr));
        let result = &reply["result"];
        let client = Client::connect(Path::new(result["socket"].as_str().unwrap())).unwrap();
        (Self { id: result["id"].as_str().unwrap().into(), client, stopped: false }, view)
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

fn bindings() -> Vec<Option<Binding>> {
    (1..=3).map(|index| Some(Binding {
        object: ObjectId { space: "pieces".into(), index, generation: 1 },
        role: "fill_color".into(),
        owner: Some(Owner::Instance {
            field: Def { kind: DefKind::Field, name: "Piece.tint".into() },
            place: "tint".into(), type_hash: TINT.into(),
        }),
    })).collect()
}

fn render(size: [u32; 2], phase: u32, base: &Base) -> RawFrameEvidence {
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
            rgba.extend_from_slice(match id {
                1 => &[255, 0, 0, 255], 2 => &[0, 255, 0, 255],
                3 => &[255, 255, 0, 255], _ => &[0, 0, 0, 255],
            });
        }
    }
    RawFrameEvidence::prepare(size, rgba, ids, bindings(), base).unwrap()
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
    assert_eq!(edit["status"], "unsupported");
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
    over[0].as_mut().unwrap().role = "x".repeat(32769);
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
