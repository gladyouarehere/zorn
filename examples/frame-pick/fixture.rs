use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Drawable;
use super::{
    Binding, Bounds, FrameId, FrameView, ObjectId, Owner, Point, Presented, SceneWindow,
    WindowPoint,
};
use crate::navigation_index::{Base, Def, DefKind, SCHEMA};

const FRAME: [u32; 2] = [8, 4];
const BACKGROUND: [u8; 3] = [0, 0, 0];
const TINT: &str = "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe";

fn base() -> Base {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../examples/frame-pick/scene.al"
    );
    let mut ctx = crate::output::Ctx::new(true, None);
    let ir = crate::pipeline::check_file(&mut ctx, source).unwrap();
    let tint = ir.types["Piece"]
        .fields
        .iter()
        .find(|field| field.name == "tint")
        .unwrap();
    assert_eq!(ir.types[&tint.ty].type_hash, TINT);
    let ir = crate::pipeline::finalize(&ir).unwrap();
    Base {
        target: "frame-pick-fixture".into(),
        generation: 5,
        ir_hash: ir.ir_hash,
        commit_id: None,
    }
}

fn object(index: u32, generation: u64) -> ObjectId {
    ObjectId {
        space: "pieces".into(),
        index,
        generation,
    }
}

fn piece(index: u32, generation: u64, x: u32, rgba: [u8; 4]) -> Drawable {
    Drawable {
        bounds: Bounds {
            x,
            y: 1,
            width: 4,
            height: 2,
        },
        rgba,
        binding: Some(Binding {
            object: object(index, generation),
            role: "fill_color".into(),
            owner: Some(Owner::Instance {
                field: Def {
                    kind: DefKind::Field,
                    name: "Piece.tint".into(),
                },
                place: "tint".into(),
                type_hash: TINT.into(),
            }),
        }),
    }
}

fn property(frame: &FrameId, at: Point) -> Value {
    json!({"kind": "property_owners", "frame": frame, "at": at, "role": "fill_color"})
}

fn query(view: &mut FrameView, owner: &Base, selection: Value) -> Value {
    let allowed = view.window_id().to_owned();
    let request = json!({"schema": SCHEMA, "base": owner, "query": selection});
    view.query(&serde_json::to_vec(&request).unwrap(), owner, |id| {
        id == allowed
    })
    .unwrap()
}

fn pick(view: &mut FrameView, owner: &Base, p: &Presented, x: u32, y: u32) -> Value {
    let WindowPoint::Framebuffer(at) = p.map_window_point(Point { x, y }) else {
        panic!("pixel outside the presented viewport: {x}, {y}");
    };
    query(view, owner, property(&p.frame, at))
}

fn expect_piece(result: Value, index: u32, generation: u64) {
    assert_eq!(result["status"], "ok", "{result}");
    assert_eq!(result["total"], 1);
    assert_eq!(
        result["items"][0]["object"],
        json!(object(index, generation))
    );
    assert_eq!(result["items"][0]["owner"]["field"]["name"], "Piece.tint");
    assert_eq!(result["items"][0]["owner"]["type_hash"], TINT);
    assert_eq!(result["guard"]["object"], result["items"][0]["object"]);
}

fn wait_frame(view: &mut FrameView, after: u64) -> Presented {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(record) = view.latest()
            && record.frame.present > after
        {
            return record;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("no confirmed presentation after {after}");
}

fn oracle(args: &[&str]) {
    assert!(
        Command::new(std::env::var_os("FRAME_PICK_ORACLE").unwrap())
            .args(args)
            .status()
            .unwrap()
            .success(),
        "X11 oracle: {args:?}"
    );
}

struct Paused(i32);

impl Paused {
    fn provider_child() -> Self {
        let pid = std::env::var("FRAME_PICK_PROVIDER").unwrap();
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap();
        let child = children.trim().parse().expect("one active window");
        assert_eq!(unsafe { libc::kill(child, libc::SIGSTOP) }, 0);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let status = std::fs::read_to_string(format!("/proc/{child}/status")).unwrap();
            if status.lines().any(|line| line.starts_with("State:\tT")) {
                break;
            }
            assert!(Instant::now() < deadline, "provider child did not stop");
            thread::sleep(Duration::from_millis(1));
        }
        Self(child)
    }
}

impl Drop for Paused {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0, libc::SIGCONT);
        }
    }
}

#[test]
#[ignore = "requires the isolated native X11 display in frame-pick.sh"]
fn native_window_frame_pick() {
    let path = PathBuf::from(std::env::var_os("AGENTLANG_WINDOW_SOCKET").unwrap());
    let current = base();
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    let (window, mut view) = SceneWindow::open(&path, [320, 240], true).unwrap();
    let pending = FrameId {
        window: view.window_id().into(),
        present: 1,
    };
    assert_eq!(
        query(
            &mut view,
            &current,
            property(&pending, Point { x: 2, y: 1 })
        )["status"],
        "frame_missed"
    );
    let left = piece(9, 1, 0, red);
    let right = piece(3, 1, 2, green);
    let raw = Drawable {
        bounds: Bounds {
            x: 7,
            y: 1,
            width: 1,
            height: 2,
        },
        rgba: blue,
        binding: None,
    };
    window
        .present(
            FRAME,
            BACKGROUND,
            &[left.clone(), right.clone(), raw.clone()],
            Some(&current),
        )
        .unwrap();
    let first = wait_frame(&mut view, 0);
    oracle(&["pixel", "60", "100", "ff0000"]);
    oracle(&["pixel", "100", "100", "00ff00"]); // Opaque foreground at the overlap.
    oracle(&["pixel", "300", "100", "0000ff"]);
    oracle(&["pixel", "60", "20", "000000"]);
    assert_eq!(
        first.map_window_point(Point { x: 60, y: 20 }),
        WindowPoint::Outside
    );
    expect_piece(pick(&mut view, &current, &first, 60, 100), 9, 1);
    expect_piece(pick(&mut view, &current, &first, 100, 100), 3, 1);
    assert_eq!(
        pick(&mut view, &current, &first, 300, 100)["status"],
        "no_match"
    );
    let WindowPoint::Framebuffer(frame_x) = first.map_window_point(Point { x: 100, y: 100 }) else {
        panic!("expected scene coordinate");
    };
    let mut hidden = property(&first.frame, frame_x);
    hidden["object"] = json!(object(9, 1));
    assert_eq!(query(&mut view, &current, hidden)["status"], "no_match");
    let geometry = view
        .visible_drawables(&current, &first.frame, frame_x, |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(geometry.len(), 1);
    assert_eq!(geometry[0].bounds, right.bounds);
    assert_eq!(geometry[0].binding, right.binding.clone().unwrap());
    let lists = json!({"kind": "visible_objects", "frame": first.frame});
    let visible = query(&mut view, &current, lists.clone());
    assert_eq!(visible["status"], "ok");
    assert_eq!(visible["total"], 2);
    let list_page = json!({"schema": SCHEMA, "base": current, "query": lists, "limit": 1});
    let page = view
        .query(&serde_json::to_vec(&list_page).unwrap(), &current, |_| true)
        .unwrap();
    assert_eq!(page["items"][0], visible["items"][0]);
    assert_eq!(page["next_offset"], 1);
    let out = property(&first.frame, Point { x: FRAME[0], y: 0 });
    assert_eq!(query(&mut view, &current, out)["status"], "no_match");

    // A structured role/region/color request on the same presented frame (DESIGN.md §8.8.2):
    // the drawn colors travel with the evidence through the provider. The right piece's center
    // is on the middle line, so "left" alone is ambiguous; the unattributed blue draw leaves
    // "right" ambiguous; adding the drawn red selects the left piece.
    let mut select = |filters: Value| {
        let mut selection = json!({"role": "fill_color"});
        selection.as_object_mut().unwrap().extend(filters.as_object().unwrap().clone());
        let request = json!({"schema": crate::observation_edit::SCHEMA, "base": current, "frame": first.frame, "select": selection});
        crate::observation_edit::select_frame(&mut view, &serde_json::to_vec(&request).unwrap(), &current, |_| true).unwrap()
    };
    assert_eq!(select(json!({"region": "left"}))["status"], "ambiguous");
    assert_eq!(select(json!({"region": "right"}))["status"], "ambiguous");
    let chosen = select(json!({"region": "left", "color": "#ff0000"}));
    assert_eq!(chosen["status"], "ok", "{chosen}");
    assert_eq!(chosen["target"]["object"], json!(object(9, 1)));
    assert_eq!(chosen["target"]["rgba"], json!(red));
    assert_eq!(chosen["scope"], "instance");
    let chosen = select(json!({"region": "right", "color": "#00ff00"}));
    assert_eq!(chosen["target"]["object"], json!(object(3, 1)), "{chosen}");

    // A view scope is checked before looking up the frame or comparing the base.
    let denied = json!({"schema": SCHEMA, "base": Base { generation: 99, ..current.clone() }, "query": property(&first.frame, frame_x)});
    let refusal = view
        .query(&serde_json::to_vec(&denied).unwrap(), &current, |_| false)
        .unwrap_err();
    assert_eq!(refusal.code, "E_NAVIGATION_DENIED");
    let refusal = view
        .query(&serde_json::to_vec(&denied).unwrap(), &current, |_| true)
        .unwrap_err();
    assert_eq!(refusal.code, "E_NAVIGATION_STALE_BASE");

    let translucent = piece(3, 1, 2, [0, 255, 0, 128]);
    window
        .present(
            FRAME,
            BACKGROUND,
            &[left.clone(), translucent],
            Some(&current),
        )
        .unwrap();
    let second = wait_frame(&mut view, first.frame.present);
    oracle(&["pixel", "100", "100", "7f8000"]);
    let hit = pick(&mut view, &current, &second, 100, 100);
    assert_eq!(hit["status"], "ambiguous");
    assert_eq!(hit["total"], 2);
    assert!(hit.get("guard").is_none());
    let mut selected = property(&second.frame, frame_x);
    selected["object"] = json!(object(9, 1));
    expect_piece(query(&mut view, &current, selected), 9, 1);

    oracle(&["resize", "400", "320"]);
    let resized = wait_frame(&mut view, second.frame.present);
    assert_eq!(resized.window_size, [400, 320]);
    assert_eq!(
        resized.viewport,
        Bounds {
            x: 0,
            y: 60,
            width: 400,
            height: 200
        }
    );
    oracle(&["pixel", "125", "135", "7f8000"]);
    assert_eq!(
        pick(&mut view, &current, &resized, 125, 135)["status"],
        "ambiguous"
    );
    expect_piece(pick(&mut view, &current, &first, 100, 100), 3, 1);

    // Drive moving and recycled objects into the nonblocking queue while presentation is delayed.
    let paused = Paused::provider_child();
    oracle(&["pixel", "125", "135", "7f8000"]);
    let mut sent = 0;
    for i in 1..=10_000 {
        let moving = piece(9, i + 1, (i % 5) as u32, red);
        match window.present(FRAME, BACKGROUND, &[moving], Some(&current)) {
            Ok(()) => sent = i,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            Err(err) => panic!("frame submission: {err}"),
        }
    }
    assert!(
        sent > 8 && sent < 10_000,
        "expected queue saturation, sent {sent}"
    );
    oracle(&["pixel", "125", "135", "7f8000"]);
    drop(paused);
    let mut moving = wait_frame(&mut view, resized.frame.present);
    let deadline = Instant::now() + Duration::from_secs(5);
    let x = (sent % 5) as u32 * 50 + 25;
    loop {
        let result = pick(&mut view, &current, &moving, x, 135);
        if result["items"]
            .get(0)
            .is_some_and(|row| row["object"]["gen"] == sent + 1)
        {
            expect_piece(result, 9, sent + 1);
            break;
        }
        assert!(Instant::now() < deadline);
        moving = wait_frame(&mut view, moving.frame.present);
    }
    oracle(&["pixel", &x.to_string(), "135", "ff0000"]);
    assert_eq!(
        pick(&mut view, &current, &first, 100, 100)["status"],
        "frame_missed"
    );

    // A trial can display pixels, but it does not publish evidence under the old base.
    window
        .present(FRAME, BACKGROUND, &[right.clone()], None)
        .unwrap();
    let trial = wait_frame(&mut view, moving.frame.present);
    oracle(&["pixel", "125", "135", "00ff00"]);
    assert_eq!(
        pick(&mut view, &current, &trial, 125, 135)["status"],
        "frame_missed"
    );
    expect_piece(pick(&mut view, &current, &moving, x, 135), 9, sent + 1);
    let restored = Base {
        generation: 6,
        ..current.clone()
    };
    assert_eq!(
        pick(&mut view, &restored, &moving, x, 135)["status"],
        "frame_missed"
    );

    // Over-budget evidence is dropped as a unit. The display still changes.
    let too_many = vec![left.clone(); super::DRAWABLES_MAX + 1];
    window
        .present(FRAME, BACKGROUND, &too_many, Some(&current))
        .unwrap();
    let oversized = wait_frame(&mut view, trial.frame.present);
    oracle(&["pixel", "25", "135", "ff0000"]);
    assert_eq!(
        pick(&mut view, &current, &oversized, 25, 135)["status"],
        "frame_missed"
    );
    drop(window);
    assert_eq!(
        pick(&mut view, &current, &oversized, 25, 135)["status"],
        "frame_missed"
    );

    let (raw_window, mut disabled) = SceneWindow::open(&path, [320, 240], false).unwrap();
    let disabled_id = FrameId {
        window: disabled.window_id().into(),
        present: 1,
    };
    assert_ne!(disabled_id.window, first.frame.window);
    assert_eq!(
        query(&mut disabled, &current, property(&disabled_id, frame_x))["status"],
        "unsupported_renderer"
    );
    raw_window
        .present(FRAME, BACKGROUND, &[left, right, raw], Some(&current))
        .unwrap();
    oracle(&["pixel", "60", "100", "ff0000"]);
    assert!(disabled.latest().is_none());
    drop(raw_window);
    let request = property(&disabled_id, frame_x);
    assert_eq!(
        query(&mut disabled, &current, request)["status"],
        "frame_missed"
    );
}

#[test]
fn logical_pixels_use_the_exact_physical_sampling_grid() {
    let frame = Presented {
        frame: FrameId {
            window: "test".into(),
            present: u64::MAX,
        },
        framebuffer: [8, 4],
        window_size: [10, 7],
        output_size: [15, 11],
        viewport: Bounds {
            x: 0,
            y: 2,
            width: 15,
            height: 7,
        },
    };
    assert_eq!(
        frame.map_window_point(Point { x: 0, y: 0 }),
        WindowPoint::Outside
    );
    assert_eq!(
        frame.map_window_point(Point { x: 4, y: 4 }),
        WindowPoint::Framebuffer(Point { x: 3, y: 2 })
    );
    assert_eq!(
        frame.map_window_point(Point { x: 9, y: 5 }),
        WindowPoint::Framebuffer(Point { x: 7, y: 3 })
    );
    assert_eq!(
        frame.map_window_point(Point { x: 10, y: 5 }),
        WindowPoint::Outside
    );
    let unknown = Presented {
        window_size: [0, 0],
        ..frame
    };
    assert_eq!(
        unknown.map_window_point(Point { x: 0, y: 0 }),
        WindowPoint::UnknownTransform
    );
}
