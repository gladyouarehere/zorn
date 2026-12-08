"""Prepare a headless project from the sandbox's own scene and libraries."""

import json
from pathlib import Path
import shutil


def _replace_section(source: str, start: str, end: str, replacement: str) -> str:
    if source.count(start) != 1 or source.count(end) != 1:
        raise ValueError(f"sandbox source changed: expected unique {start!r} and {end!r}")
    before, rest = source.split(start, 1)
    _, after = rest.split(end, 1)
    return before + replacement + end + after


def prepare(root: Path, directory: Path, width: int, height: int) -> Path:
    """Create the project under directory and return its sandbox.zornproj path.

    Launch the project paused with zorn-host, then tick sandbox once per frame.
    Inspect sandbox state fields frames and checksum; set validate to false before
    measurement. Each new host starts with frames=0 and validate=true.
    """
    if type(width) is not int or type(height) is not int or width <= 0 or height <= 0:
        raise ValueError("frame dimensions must be positive integers")

    sandbox = root / "examples/sandbox"
    source = (sandbox / "sandbox.zorn").read_text()
    source = _replace_section(source, "struct Window {", "struct Transform {", "")
    source = _replace_section(source, "struct Keys {", "fn vec(", """struct Sandbox {
    image: render::Frame, world: World, camera: Camera,
    frames: u64, validate: bool, checksum: u64,
}
cell sandbox { state: Sandbox; caps: []; }

""")
    source = _replace_section(source, "fn sandbox.init()", "fn move_on_path(", f"""fn sandbox.init() -> Sandbox {{
    return Sandbox {{
        image: render::frame({width}usize, {height}usize), world: initial_world(),
        camera: Camera {{ position: vec(-4.0, 3.0, 10.0), yaw: -0.25, pitch: -0.15, velocity: vec(0.0, 0.0, 0.0) }},
        frames: 0u64, validate: true, checksum: 0u64,
    }};
}}

""")
    original_hooks = """fn sandbox.step(inout s: Sandbox, dt: f64) caps [window] -> void {
    if s.closed { return; }
    read_events(inout s);
    if s.closed { return; }
    let elapsed = cast<f32>(dt);
    move_camera(inout s.camera, in s.keys, elapsed);
    update_world(inout s.world, elapsed);
    if s.render_width == 0 || s.render_height == 0 { return; }
    if s.pending_image.width != cast<usize>(s.render_width) || s.pending_image.height != cast<usize>(s.render_height) {
        s.pending_image = render::frame(cast<usize>(s.render_width), cast<usize>(s.render_height));
    }
    draw_world(inout s.pending_image, in s.world, s.camera);
    let regions = accepted_regions(in s.pending_image);
    let objects = world_objects(in s.world);
    snapshot_names(inout s.pending_names, in s.world);
    assert s.frames != 18446744073709551615u64;
    let result = zorn_window_present(s.window, in s.pending_image.rgba, cast<u32>(s.pending_image.width), cast<u32>(s.pending_image.height));
    if result == 0 {
        swap(inout s.image, inout s.pending_image);
        s.pick_regions = regions;
        s.pick_objects = objects;
        swap(inout s.pick_names, inout s.pending_names);
        s.frames += 1;
    }
    else if result != -11 { s.display_error = result; close_window(inout s); }
}
fn sandbox.destroy(inout s: Sandbox) caps [window] -> void { if !s.closed { close_window(inout s); } }
"""
    if source.count(original_hooks) != 1:
        raise ValueError("sandbox source changed: expected original step and destroy hooks")
    source = source.replace(original_hooks, """fn sandbox.step(inout s: Sandbox, _dt: f64) -> void {
    let k = cast<f32>(s.frames % 64u64);
    s.camera.position = vec(-4.0 + k * 0.125, 3.0, 10.0 - k * 0.125);
    s.camera.yaw = -0.25 + k * 0.0078125;
    s.camera.pitch = -0.15;
    s.camera.velocity = vec(0.0, 0.0, 0.0);
    update_world(inout s.world, 0.016f32);
    draw_world(inout s.image, in s.world, s.camera);
    if s.validate {
        let mut hash = 14695981039346656037u64;
        let mut i = 0usize;
        while i < bytes_len(in s.image.rgba) {
            hash = wrapping_mul(hash ^ cast<u64>(bytes_get(in s.image.rgba, i)), 1099511628211u64);
            i += 1usize;
        }
        s.checksum = hash;
    }
    s.frames += 1u64;
}
""")

    project = directory / "examples/sandbox"
    (project / "render").mkdir(parents=True, exist_ok=True)
    math = directory / "stdlib/math3d"
    math.mkdir(parents=True, exist_ok=True)
    (project / "sandbox.zorn").write_text(source)
    (project / "sandbox.zornproj").write_text(json.dumps({
        "format": "zorn.project/v2", "sources": ["sandbox.zorn", "meshes.zorn"],
        "libraries": ["render/render.zornproj", "../../stdlib/math3d/math3d.zornproj"],
    }))
    shutil.copyfile(sandbox / "meshes.zorn", project / "meshes.zorn")
    for name in ("render.zornproj", "raster.zorn"):
        shutil.copyfile(sandbox / "render" / name, project / "render" / name)
    for name in ("math3d.zornproj", "scalar.zorn", "vector.zorn", "matrix.zorn", "quaternion.zorn", "noise.zorn"):
        shutil.copyfile(root / "stdlib/math3d" / name, math / name)
    return project / "sandbox.zornproj"
