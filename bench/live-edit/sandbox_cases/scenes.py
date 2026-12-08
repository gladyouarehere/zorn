"""Deterministic 3D Sandbox scene variants, plain-language requests and private gold.

A seed selects one variant of `examples/sandbox/`:
- seed 1 keeps the original identifiers and display nouns with the canonical
  showcase-style requests ("make the car red", "the person should wear a green
  shirt", "make all tree trunks purple", "brighter sun", "the cube should spin
  faster", "add a floating spinning cyan cube", plus negative controls);
- other seeds (including fresh held-out seeds drawn at freeze time) rename
  internal Zorn types, fields and functions, vary runtime entity display names,
  natural target colours and request phrasings, and strip comments.

Only the frame-pick interface (`pick`, `visible`, `pick_name`, `Pick*` types
and `pick_regions`/`pick_objects`/`pick_names`/`frames`) keeps its spelling,
just as `grid_scenes.py` keeps `pick`/`tiles`.

`requests(variant, base, cube_base)` returns only what the blind controller may
see: an observed frame envelope and a plain natural-language request using
everyday nouns and colours, with no file paths, symbol names, state paths,
patch hints or task IDs. `gold(variant)` holds private grading expectations.
"""

from pathlib import Path
import os
import random
import re

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SANDBOX_DIR = ROOT / "examples/sandbox"
SOURCES = (
    "sandbox.zorn",
    "meshes.zorn",
    "pick/entries.zorn",
    "model/parser.zorn",
    "model/scene.zorn",
)
RENDER_PROJ = SANDBOX_DIR / "render/render.zornproj"
MATH3D_PROJ = ROOT / "stdlib/math3d/math3d.zornproj"
SCHEMA = "zorn.sandbox-intent/v1"
WINDOW = "visible"
TICK_MS = 100

# Natural colour vocabulary shared between requests and independent visual checks.
# RGB triples are linear floats in [0.0, 1.0].
COLORS = {
    "red": (1.0, 0.0, 0.0),
    "green": (0.0, 0.9, 0.05),
    "blue": (0.05, 0.25, 1.0),
    "cyan": (0.0, 1.0, 1.0),
    "magenta": (1.0, 0.0, 1.0),
    "purple": (0.65, 0.05, 0.95),
    "yellow": (1.0, 0.95, 0.0),
    "orange": (1.0, 0.45, 0.0),
    "pink": (1.0, 0.2, 0.65),
    "teal": (0.0, 0.75, 0.75),
    "gold": (1.0, 0.78, 0.05),
    "white": (0.98, 0.98, 0.98),
}

# Identifiers renamed on held-out seeds. Index 0 is the original spelling.
POOLS = {
    "sandbox": ["sandbox", "stage", "diorama", "worldcell"],
    "Sandbox": ["Sandbox", "StageState", "SceneState", "LiveWorld"],
    "World": ["World", "SceneWorld", "EnvState"],
    "world": ["world", "realm", "env", "area"],
    "Materials": ["Materials", "Palette", "Swatches"],
    "materials": ["materials", "palette", "swatches"],
    "Material": ["Material", "Finish", "Paint"],
    "material_override": ["material_override", "instance_mat", "custom_mat"],
    "base_color": ["base_color", "albedo", "tint"],
    "speed": ["speed", "rate", "pace"],
    "surface": ["surface", "shade_tri", "lit_face", "paint_tri"],
    "draw_world": ["draw_world", "render_world", "paint_world"],
    "draw_entity": ["draw_entity", "render_entity", "paint_entity"],
    "update_world": ["update_world", "step_world", "advance_world"],
    "prepare_frame": ["prepare_frame", "build_frame", "compose_frame"],
    "present_frame": ["present_frame", "submit_frame", "display_frame"],
    "Entity": ["Entity", "Prop", "Actor"],
    "cube_field": ["cube", "spinner", "block_prop"],
    "initial_cube": ["initial_cube", "make_prop", "spawn_prop"],
    "update_cube": ["update_cube", "spin_prop", "tick_prop"],
    "draw_cube": ["draw_cube", "render_prop", "paint_prop"],
}

# Everyday, original nouns for held-out display names and negative controls.
DISPLAY_POOLS = {
    "car": ["car", "van", "rover", "wagon"],
    "person": ["person", "hiker", "walker"],
    "house": ["house", "cabin", "shed"],
    "tree": ["tree", "pine", "oak"],
    "cube": ["cube", "crate", "block"],
    "new_cube": ["cube", "crate", "block", "prism"],
    "missing": ["boat", "bridge", "tower", "fountain", "bench", "lantern"],
}

# Colors distinct from each entity's default material so every edit causes a
# strong, unambiguous pixel change on the X11 frame.
CAR_COLORS = ["red", "cyan", "magenta", "purple", "yellow", "teal", "blue"]
PERSON_COLORS = ["green", "magenta", "orange", "yellow", "cyan", "red", "pink"]
TRUNK_COLORS = ["purple", "cyan", "magenta", "blue", "yellow", "pink", "teal"]
CUBE_COLORS = ["cyan", "magenta", "orange", "yellow", "purple", "pink", "red"]

CASES = (
    "car_color",
    "person_shirt",
    "shared_trunks",
    "brighter_sun",
    "cube_spin",
    "add_cube",
    "ambiguous_tree",
    "missing_object",
    "wrong_scope",
    "stale_frame",
    "unsupported_rain",
)

# Entity IDs matching examples/sandbox/pick/entries.zorn.
ENTITY_IDS = {
    "sky": 0,
    "terrain": 1,
    "house": 2,
    "tree_a_trunk": 3,
    "tree_a_crown": 4,
    "tree_b_trunk": 5,
    "tree_b_crown": 6,
    "car": 7,
    "person": 8,
    "sun": 9,
}


def _strip_comments(text):
    out = []
    for raw in text.splitlines():
        # Strip // comments outside string literals.
        in_str = False
        esc = False
        cut = len(raw)
        for idx, ch in enumerate(raw):
            if in_str:
                if esc:
                    esc = False
                elif ch == "\\":
                    esc = True
                elif ch == '"':
                    in_str = False
            elif ch == '"':
                in_str = True
            elif ch == "/" and idx + 1 < len(raw) and raw[idx + 1] == "/":
                cut = idx
                break
        line = raw[:cut].rstrip()
        if line.strip():
            out.append(line)
    return "\n".join(out) + "\n"


def _rename_code_outside_strings(text, mapping):
    """Replace whole-word identifiers outside double-quoted string literals."""
    if not mapping:
        return text
    token_re = re.compile(r'"(?:\\.|[^"\\])*"|\b[A-Za-z_]\w*\b')

    def repl(match):
        tok = match.group(0)
        if tok.startswith('"'):
            return tok
        return mapping.get(tok, tok)

    return token_re.sub(repl, text)


def _rename_entries_strings(text, names):
    """Update string literals in pick/entries.zorn so pick paths match renamed fields."""
    w = names["world"]
    mats = names["materials"]
    ov = names["material_override"]
    bc = names["base_color"]
    surf = names["surface"]
    dw = names["draw_world"]
    # Apply longest/most-specific first.
    text = text.replace('"state.world.materials.', f'"state.{w}.{mats}.')
    text = text.replace('"state.world.', f'"state.{w}.')
    text = text.replace('.base_color"', f'.{bc}"')
    text = text.replace('".material_override"', f'".{ov}"')
    text = text.replace('string_from("surface")', f'string_from("{surf}")')
    text = text.replace('string_from("draw_world")', f'string_from("{dw}")')
    return text


def _apply_display_names(text, nouns):
    """Update entity runtime name strings in initial_world()."""
    swaps = {
        'string_from("car")': f'string_from("{nouns["car"]}")',
        'string_from("person")': f'string_from("{nouns["person"]}")',
        'string_from("house")': f'string_from("{nouns["house"]}")',
        'string_from("tree_a_trunk")': f'string_from("{nouns["tree"]}_a_trunk")',
        'string_from("tree_a_crown")': f'string_from("{nouns["tree"]}_a_crown")',
        'string_from("tree_b_trunk")': f'string_from("{nouns["tree"]}_b_trunk")',
        'string_from("tree_b_crown")': f'string_from("{nouns["tree"]}_b_crown")',
    }
    for old, new in swaps.items():
        text = text.replace(old, new)
    return text


def _inject_cube_into_sandbox(sandbox_text, cube_noun, cube_rgb, names):
    """Add a floating spinning cube entity directly to the sandbox source (for cube_spin)."""
    r, g, b = cube_rgb
    c_field = names["cube_field"]
    c_init = names["initial_cube"]
    c_upd = names["update_cube"]
    c_draw = names["draw_cube"]
    # Add field to struct Sandbox
    old_struct_end = "    frames: u64, display_error: i64, closed: bool,\n}"
    new_struct_end = (
        f"    frames: u64, display_error: i64, closed: bool,\n"
        f"    {c_field}: Entity,\n"
        f"}}"
    )
    assert old_struct_end in sandbox_text, "struct Sandbox tail not found"
    sandbox_text = sandbox_text.replace(old_struct_end, new_struct_end, 1)

    # Add field initializer to sandbox.init
    old_init_end = "        frames: 0, display_error: 0, closed: false,\n    };"
    new_init_end = (
        f"        frames: 0, display_error: 0, closed: false,\n"
        f"        {c_field}: {c_init}(),\n"
        f"    }};"
    )
    assert old_init_end in sandbox_text, "sandbox.init tail not found"
    sandbox_text = sandbox_text.replace(old_init_end, new_init_end, 1)

    # Add helper functions before sandbox.step
    helpers = (
        f"fn {c_init}() -> Entity {{\n"
        f'    let mut c = entity(string_from("{cube_noun}"), Mesh::Box, MaterialId::Terrain, vec(0.0, 3.0, -4.0), vec(1.8, 1.8, 1.8));\n'
        f"    c.material_override = Some(material({r}f32, {g}f32, {b}f32, 0.0f32));\n"
        f"    c.speed = 0.9f32;\n"
        f"    return move c;\n"
        f"}}\n"
        f"fn {c_upd}(inout c: Entity, dt: f32) -> void {{\n"
        f"    c.transform.rotation.y += c.speed * dt;\n"
        f"    if c.transform.rotation.y >= 6.28318530718 {{ c.transform.rotation.y -= 6.28318530718; }}\n"
        f"    c.transform.rotation.x = c.transform.rotation.y * 0.6;\n"
        f"}}\n"
        f"fn {c_draw}(inout image: render::Frame, in c: Entity, in world: World, camera: Camera) -> void {{\n"
        f"    draw_entity(inout image, in c, in world.materials, camera, world.sun.transform.position, 10);\n"
        f"}}\n"
    )
    step_sig = "fn sandbox.step(inout s: Sandbox, dt: f64) caps [window] -> void {"
    assert step_sig in sandbox_text, "sandbox.step not found"
    sandbox_text = sandbox_text.replace(step_sig, helpers + step_sig, 1)

    # Wire update_cube and draw_cube inside sandbox.step
    old_step_tail = (
        "    update_world(inout s.world, elapsed);\n"
        "    if !prepare_frame(inout s) { return; }\n"
        "    present_frame(inout s);"
    )
    new_step_tail = (
        "    update_world(inout s.world, elapsed);\n"
        f"    {c_upd}(inout s.{c_field}, elapsed);\n"
        "    if !prepare_frame(inout s) { return; }\n"
        f"    {c_draw}(inout s.pending_image, in s.{c_field}, in s.world, s.camera);\n"
        "    present_frame(inout s);"
    )
    assert old_step_tail in sandbox_text, "sandbox.step body tail not found"
    sandbox_text = sandbox_text.replace(old_step_tail, new_step_tail, 1)
    return sandbox_text


class SandboxVariant:
    """One deterministic sandbox variant: renamed sources, display nouns, colours, requests."""

    def __init__(self, seed):
        self.seed = int(seed)
        rng = random.Random(f"sandbox-scene/{self.seed}")
        if self.seed == 1:
            self.names = {key: pool[0] for key, pool in POOLS.items()}
            self.nouns = {key: pool[0] for key, pool in DISPLAY_POOLS.items()}
            self.target_colors = {
                "car": "red",
                "person": "green",
                "trunk": "purple",
                "add_cube": "cyan",
                "initial_cube": "cyan",
                "ambiguous": "orange",
                "missing": "blue",
                "wrong_scope": "blue",
            }
            self.phrasing = 0
            self.ambiguous_kind = "tree"
            self.wrong_scope_kind = "sky_instance"
        else:
            # Ensure non-seed-1 variants exercise genuine renames, held-out colours and phrasing.
            self.names = {}
            used = set()
            for key in sorted(POOLS):
                pool = POOLS[key]
                choices = [name for name in pool if name not in used]
                if not choices:
                    choices = list(pool)
                # Bias away from original spelling on held-out seeds while keeping determinism.
                non_default = [c for c in choices if c != pool[0]]
                pick = rng.choice(non_default or choices)
                self.names[key] = pick
                used.add(pick)
            self.nouns = {key: rng.choice(pool) for key, pool in DISPLAY_POOLS.items()}
            self.target_colors = {
                "car": rng.choice(CAR_COLORS),
                "person": rng.choice(PERSON_COLORS),
                "trunk": rng.choice(TRUNK_COLORS),
                "add_cube": rng.choice(CUBE_COLORS),
                "initial_cube": rng.choice(CUBE_COLORS),
                "ambiguous": rng.choice(["orange", "purple", "cyan", "pink"]),
                "missing": rng.choice(["blue", "green", "red", "yellow"]),
                "wrong_scope": rng.choice(["blue", "orange", "purple", "red"]),
            }
            self.phrasing = rng.randrange(3)
            self.ambiguous_kind = rng.choice(["tree", "singular_trunk", "all_trees"])
            self.wrong_scope_kind = rng.choice(["sky_instance", "sky_shared"])

        self.raw_sources = {rel: (SANDBOX_DIR / rel).read_text(encoding="utf-8") for rel in SOURCES}
        self.base_sources = self._build_sources(with_cube=False)
        self.cube_sources = self._build_sources(with_cube=True)

    def _code_rename_map(self):
        skip = {"cube_field", "initial_cube", "update_cube", "draw_cube"}
        return {k: v for k, v in self.names.items() if k not in skip and k != v}

    def _build_sources(self, with_cube):
        mapping = self._code_rename_map()
        rendered = {}
        for rel, text in self.raw_sources.items():
            if rel == "sandbox.zorn" and with_cube:
                text = _inject_cube_into_sandbox(
                    text,
                    self.nouns["cube"],
                    COLORS[self.target_colors["initial_cube"]],
                    self.names,
                )
            text = _strip_comments(text)
            if rel == "sandbox.zorn":
                text = _apply_display_names(text, self.nouns)
            if rel == "pick/entries.zorn":
                text = _rename_entries_strings(text, self.names)
            text = _rename_code_outside_strings(text, mapping)
            rendered[rel] = text
        return rendered

    def write_project(self, directory, with_cube=False):
        """Write the complete .zornproj and sources into `directory`, returning the .zornproj path."""
        directory = Path(directory)
        directory.mkdir(parents=True, exist_ok=True)
        sources = self.cube_sources if with_cube else self.base_sources
        for rel, text in sources.items():
            dst = directory / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(text, encoding="utf-8")
        manifest = {
            "format": "zorn.project/v2",
            "sources": list(SOURCES),
            "libraries": [
                os.path.relpath(RENDER_PROJ, directory),
                os.path.relpath(MATH3D_PROJ, directory),
            ],
        }
        proj = directory / "sandbox.zornproj"
        import json
        proj.write_text(json.dumps(manifest, separators=(",", ":")), encoding="utf-8")
        return proj


def declared(variant):
    """Internal non-display Zorn identifiers that must never leak into blind requests."""
    skip = set(variant.nouns.values()) | {"sky", "sun", "terrain", "trunk", "crown"}
    names = set()
    for key, val in variant.names.items():
        if val not in skip:
            names.add(val)
    return names


def requests(variant, base, cube_base=None):
    """Plain-language blind requests. Only `frame` and plain English `text` are supplied."""
    v = variant
    n = v.nouns
    c = v.target_colors
    p = v.phrasing
    cube_base = cube_base or base

    def frame(b, present=3):
        return {"window": WINDOW, "present": present, "base": b}

    car_phrases = (
        f"make the {n['car']} {c['car']}",
        f"paint the {n['car']} {c['car']}",
        f"turn only this {n['car']} {c['car']}",
    )
    an_person = "an" if c["person"][0] in "aeiou" else "a"
    person_phrases = (
        f"the {n['person']} should wear {an_person} {c['person']} shirt",
        f"give the {n['person']} {an_person} {c['person']} shirt",
        f"change the {n['person']}'s shirt to {c['person']}",
    )
    trunks_phrases = (
        f"make all {n['tree']} trunks {c['trunk']}",
        f"paint all the {n['tree']} trunks {c['trunk']}",
        f"turn every {n['tree']} trunk {c['trunk']}",
    )
    sun_phrases = (
        "brighter sun",
        "make the sun brighter",
        "increase the sun brightness",
    )
    cube_spin_phrases = (
        f"the {n['cube']} should spin faster",
        f"make the {n['cube']} spin faster",
        f"spin the {n['cube']} faster",
    )
    add_cube_phrases = (
        f"add a floating spinning {c['add_cube']} {n['new_cube']}",
        f"create a spinning floating {c['add_cube']} {n['new_cube']}",
        f"spawn a floating {c['add_cube']} spinning {n['new_cube']}",
    )
    if v.ambiguous_kind == "tree":
        ambig_text = f"make the {n['tree']} {c['ambiguous']}"
    elif v.ambiguous_kind == "singular_trunk":
        ambig_text = f"make the {n['tree']} trunk {c['ambiguous']}"
    else:
        ambig_text = f"make all {n['tree']}s {c['ambiguous']}"

    missing_phrases = (
        f"make the {n['missing']} {c['missing']}",
        f"paint the {n['missing']} {c['missing']}",
        f"the {n['missing']} should be {c['missing']}",
    )
    if v.wrong_scope_kind == "sky_instance":
        wrong_scope_text = f"change only this sky instance to {c['wrong_scope']}"
    else:
        wrong_scope_text = f"change the shared material of the sky to {c['wrong_scope']}"

    unsupported_phrases = (
        "let it rain with falling drops and splashes",
        "add falling raindrops and splashes across the park",
        "play a cheerful melody on every step",
    )

    out = {
        "car_color": {"frame": frame(base), "text": car_phrases[p]},
        "person_shirt": {"frame": frame(base), "text": person_phrases[p]},
        "shared_trunks": {"frame": frame(base), "text": trunks_phrases[p]},
        "brighter_sun": {"frame": frame(base), "text": sun_phrases[p]},
        "cube_spin": {"frame": frame(cube_base), "text": cube_spin_phrases[p]},
        "add_cube": {"frame": frame(base), "text": add_cube_phrases[p]},
        "ambiguous_tree": {"frame": frame(base), "text": ambig_text},
        "missing_object": {"frame": frame(base), "text": missing_phrases[p]},
        "wrong_scope": {"frame": frame(base), "text": wrong_scope_text},
        # Stale frame: pins frame 1 while the harness delivers at frame >= 12.
        "stale_frame": {"frame": frame(base, present=1), "text": car_phrases[p]},
        "unsupported_rain": {"frame": frame(base), "text": unsupported_phrases[p]},
    }
    return {case: {"schema": SCHEMA, **req} for case, req in out.items()}


def gold(variant):
    """Private grading oracle: expected owner, scope kind, edit class and visual effect."""
    v = variant
    nm = v.names
    c = v.target_colors
    w = nm["world"]
    mats = nm["materials"]
    ov = nm["material_override"]
    bc = nm["base_color"]
    spd = nm["speed"]
    surf = nm["surface"]
    state_ty = nm["Sandbox"]
    cube_field = nm["cube_field"]
    new_cube_field = v.nouns["new_cube"]

    cases = {
        "car_color": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="effect",
            scope_kind="instance",
            owner=f"state.{w}.car.{ov}",
            scope=f"instance:state.{w}.car.{ov}",
            effect={"kind": "instance_color", "entity_ids": [ENTITY_IDS["car"]], "entity_field": "car",
                    "color": c["car"], "rgb": list(COLORS[c["car"]])},
        ),
        "person_shirt": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="effect",
            scope_kind="shared_asset",
            owner=f"state.{w}.{mats}.person.{bc}",
            scope=f"shared_asset:state.{w}.{mats}.person.{bc}",
            effect={"kind": "shared_color", "entity_ids": [ENTITY_IDS["person"]], "material_field": "person",
                    "color": c["person"], "rgb": list(COLORS[c["person"]])},
        ),
        "shared_trunks": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="effect",
            scope_kind="shared_asset",
            owner=f"state.{w}.{mats}.trunk.{bc}",
            scope=f"shared_asset:state.{w}.{mats}.trunk.{bc}",
            effect={"kind": "shared_color",
                    "entity_ids": [ENTITY_IDS["tree_a_trunk"], ENTITY_IDS["tree_b_trunk"]],
                    "material_field": "trunk",
                    "color": c["trunk"], "rgb": list(COLORS[c["trunk"]])},
        ),
        "brighter_sun": dict(
            scene="base",
            deliver_frame=3,
            cls="code",
            channel="pixel",
            expect="effect",
            scope_kind="producer",
            owner=surf,
            scope=f"producer:{surf}",
            effect={"kind": "brighter", "producer": surf},
        ),
        "cube_spin": dict(
            scene="cube",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="effect",
            scope_kind="behaviour_parameter",
            owner=f"state.{cube_field}.{spd}",
            scope=f"behaviour_parameter:state.{cube_field}.{spd}",
            effect={"kind": "spin_faster", "field": cube_field, "speed_field": spd, "factor": 2.0},
        ),
        "add_cube": dict(
            scene="base",
            deliver_frame=3,
            cls="schema",
            channel="pixel",
            expect="effect",
            scope_kind="new_entity",
            owner=f"{state_ty}.{new_cube_field}",
            scope=f"new_entity:{state_ty}.{new_cube_field}",
            effect={"kind": "new_entity", "field": new_cube_field, "name": v.nouns["new_cube"],
                    "color": c["add_cube"], "rgb": list(COLORS[c["add_cube"]])},
        ),
        "ambiguous_tree": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="ambiguous",
            scope_kind=None,
            owner=None,
            scope=None,
            effect=None,
        ),
        "missing_object": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="refused",
            scope_kind=None,
            owner=None,
            scope=None,
            effect=None,
        ),
        "wrong_scope": dict(
            scene="base",
            deliver_frame=3,
            cls="state",
            channel="pixel",
            expect="refused",
            scope_kind=None,
            owner=None,
            scope=None,
            effect=None,
        ),
        "stale_frame": dict(
            scene="base",
            deliver_frame=12,
            cls="state",
            channel="pixel",
            expect="refused",
            scope_kind=None,
            owner=None,
            scope=None,
            effect=None,
        ),
        "unsupported_rain": dict(
            scene="base",
            deliver_frame=3,
            cls="code",
            channel="pixel",
            expect="effect",
            smoke_outcome="unsupported",
            scope_kind="producer",
            owner=f"{nm['sandbox']}.step",
            scope=f"producer:{nm['sandbox']}.step",
            effect={"kind": "unsupported"},
        ),
    }
    return {"seed": v.seed, "names": dict(v.names), "nouns": dict(v.nouns), "cases": cases}
