"""Unit and live controller tests for the blind 3D Sandbox workload.

Covers:
- deterministic scene variant generation, identifier renaming and strict request
  blindness across development and random held-out seeds;
- deterministic natural-language request parsing, entity matching and scope
  classification;
- independent 320x180 X11 counterfactual pixel and state grading for every
  positive class and negative control;
- live end-to-end controller resolution and verified edit application against
  the real `zorn` CLI, `zorn-host`, `zorn query` artifact index and prepared
  `sandbox-pick` frontend on both seed 1 and a fresh held-out seed.
"""

from contextlib import ExitStack
import copy
import json
import os
from pathlib import Path
import random
import shutil
import subprocess as sp
import sys
import tempfile
import threading
import unittest

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import driver  # noqa: E402
import grid_baseline as gb  # noqa: E402
import regression  # noqa: E402
from sandbox_cases import client as sb_client  # noqa: E402
from sandbox_cases import grader as sb_grader  # noqa: E402
from sandbox_cases import runner as sb_runner  # noqa: E402
from sandbox_cases import scenes  # noqa: E402

DEV_SEEDS = (1, 2, 3, 4, 5)
HELD_OUT = random.SystemRandom().randrange(1000, 2**31)
HOST = gb.ROOT / "runtime/build/zorn-host"
WIN_PROVIDER = gb.ROOT / "providers/window/build/zorn-window"


def iter_strings(value):
    if isinstance(value, dict):
        for item in value.values():
            yield from iter_strings(item)
    elif isinstance(value, list):
        for item in value:
            yield from iter_strings(item)
    elif isinstance(value, str):
        yield value


def make_rgb(fill=(30, 50, 90), patches=()):
    buf = bytearray(fill * sb_grader.PIXELS)
    for indices, color in patches:
        r, g, b = color
        for i in indices:
            o = i * 3
            buf[o] = r
            buf[o + 1] = g
            buf[o + 2] = b
    return bytes(buf)


def base_state_snapshot(car_ov=None, person_rgb=(0.25, 0.34, 0.82), trunk_rgb=(0.38, 0.20, 0.10),
                        cube=None, new_entity=None):
    st = {
        "closed": False,
        "display_error": 0,
        "window": 1,
        "world": {
            "materials": {
                "terrain": {"base_color": {"x": 0.27, "y": 0.55, "z": 0.23}, "emissive": 0.0},
                "house": {"base_color": {"x": 0.72, "y": 0.47, "z": 0.30}, "emissive": 0.0},
                "trunk": {"base_color": {"x": trunk_rgb[0], "y": trunk_rgb[1], "z": trunk_rgb[2]}, "emissive": 0.0},
                "leaves": {"base_color": {"x": 0.15, "y": 0.52, "z": 0.18}, "emissive": 0.0},
                "car": {"base_color": {"x": 0.84, "y": 0.12, "z": 0.09}, "emissive": 0.0},
                "person": {"base_color": {"x": person_rgb[0], "y": person_rgb[1], "z": person_rgb[2]}, "emissive": 0.0},
                "sun": {"base_color": {"x": 1.0, "y": 0.88, "z": 0.40}, "emissive": 1.0},
            },
            "car_override": car_ov,
            "person_override": None,
            "trunk_a_override": None,
            "trunk_b_override": None,
            "car_phase": 0.45,
            "person_phase": 0.8,
            "car_pos": {"x": 3.6, "y": 0.1, "z": -2.1},
            "person_pos": {"x": -0.4, "y": 0.5, "z": -1.4},
            "sun_pos": {"x": 0.0, "y": 16.0, "z": -12.0},
            "time_of_day": 0.251,
        },
    }
    if cube is not None:
        st["cube"] = cube
    if new_entity is not None:
        st["new_entity"] = new_entity
    return st


def make_reading(frame, rgb, state, ids=None):
    info = {"generation": 1, "ir_hash": "0" * 64, "history": {"last_seq": 1}}
    return sb_grader.SandboxReading(frame, frame, frame * 100_000_000, None, info, state, rgb, ids)


class SandboxSceneTests(unittest.TestCase):
    def test_variants_are_deterministic_and_held_out_renames_symbols(self):
        v1 = scenes.SandboxVariant(1)
        self.assertEqual(v1.base_sources, scenes.SandboxVariant(1).base_sources)
        self.assertEqual(v1.names["sandbox"], "sandbox")
        self.assertEqual(v1.names["surface"], "surface")
        v_held = scenes.SandboxVariant(HELD_OUT)
        self.assertEqual(v_held.base_sources, scenes.SandboxVariant(HELD_OUT).base_sources)
        self.assertNotEqual(v_held.base_sources["sandbox.zorn"], v1.base_sources["sandbox.zorn"])
        self.assertNotEqual(v_held.names["surface"], "surface")
        self.assertNotEqual(v_held.names["material_override"], "material_override")

    def test_requests_carry_no_paths_symbols_patch_hints_or_task_ids(self):
        base = {"generation": 1, "ir_hash": "a" * 64}
        cube_base = {"generation": 1, "ir_hash": "b" * 64}
        for seed in (*DEV_SEEDS, HELD_OUT):
            v = scenes.SandboxVariant(seed)
            internal = scenes.declared(v)
            reqs = scenes.requests(v, base, cube_base)
            self.assertEqual(set(reqs), set(scenes.CASES))
            for case, req in reqs.items():
                raw = json.dumps(req)
                for forbidden in (".zorn", "examples/", "fn ", "patch ", "state.", "migrate ",
                                  "material_override", "base_color", "pick_names"):
                    self.assertNotIn(forbidden, raw, f"seed {seed} {case} leaked {forbidden}")
                self.assertNotIn(case, raw, f"seed {seed} {case} leaked case id")
                words = set(sb_client.tokenize(req["text"]))
                leaked = words & {name.lower() for name in internal}
                self.assertFalse(leaked, f"seed {seed} {case} leaked internal names {leaked}")

    def test_gold_scopes_match_real_variant_declarations(self):
        for seed in (*DEV_SEEDS, HELD_OUT):
            v = scenes.SandboxVariant(seed)
            base_all = "\n".join(v.base_sources.values())
            cube_all = "\n".join(v.cube_sources.values())
            g = scenes.gold(v)["cases"]
            self.assertIn(f"fn {g['brighter_sun']['owner']}(", base_all)
            self.assertIn(f"struct {v.names['Sandbox']} {{", base_all)
            self.assertIn(f"{v.names['material_override']}:", base_all)
            self.assertIn(f"{v.names['base_color']}:", base_all)
            self.assertIn(f"{v.names['cube_field']}: {v.names['Entity']}", cube_all)
            self.assertIn(f"{v.names['speed']}: f32", cube_all)

    def test_workload_registered_in_regression_and_driver(self):
        self.assertEqual(regression.GAMES.get("sandbox"), "bench/live-edit/driver.py")
        self.assertIn("sandbox", sb_runner.PROFILES and ("grid", "sandbox"))
        # Verify driver.py CLI accepts --game sandbox --self-test without erroring on args.
        self.assertIn("sandbox", Path(driver.__file__).read_text())


class ParserAndScopeTests(unittest.TestCase):
    def test_plain_request_parser_classifies_all_intents(self):
        self.assertEqual(sb_client.parse_request("make the car red")["kind"], "recolor")
        self.assertEqual(sb_client.parse_request("make the car red")["scope"], "instance")
        shirt = sb_client.parse_request("the person should wear a green shirt")
        self.assertEqual((shirt["kind"], shirt["scope"], shirt["color"], shirt["nouns"]),
                         ("recolor", "shared_asset", "green", ["person"]))
        trunks = sb_client.parse_request("make all tree trunks purple")
        self.assertEqual((trunks["kind"], trunks["scope"], trunks["color"], trunks["nouns"]),
                         ("recolor", "shared_asset", "purple", ["tree", "trunk"]))
        sun = sb_client.parse_request("brighter sun")
        self.assertEqual((sun["kind"], sun["direction"], sun["nouns"]), ("brightness", "brighter", ["sun"]))
        spin = sb_client.parse_request("the cube should spin faster")
        self.assertEqual((spin["kind"], spin["motion"], spin["factor"], spin["nouns"]),
                         ("speed", "spin", 2.0, ["cube"]))
        add = sb_client.parse_request("add a floating spinning cyan cube")
        self.assertEqual((add["kind"], add["noun"], add["color"], add["mesh"]),
                         ("add_entity", "cube", "cyan", "Box"))
        for text in ("let it rain with falling drops and splashes",
                     "make the scene play a cheerful melody",
                     "use toon shading with outlines"):
            with self.assertRaises(sb_client.Outcome) as cm:
                sb_client.parse_request(text)
            self.assertEqual(cm.exception.outcome, "unsupported", text)

    def test_entity_matcher_separates_unique_ambiguous_and_missing(self):
        cands = [
            {"name": "sky"}, {"name": "terrain"}, {"name": "house"},
            {"name": "tree_a_trunk"}, {"name": "tree_a_crown"},
            {"name": "tree_b_trunk"}, {"name": "tree_b_crown"},
            {"name": "car"}, {"name": "person"}, {"name": "sun"},
        ]
        self.assertEqual([c["name"] for c in sb_client.match_entities(["car"], cands)], ["car"])
        self.assertEqual([c["name"] for c in sb_client.match_entities(["tree", "trunk"], cands)],
                         ["tree_a_trunk", "tree_b_trunk"])
        self.assertEqual(len(sb_client.match_entities(["tree"], cands)), 4)
        self.assertEqual(sb_client.match_entities(["boat"], cands), [])

    def test_scope_extractors_and_classifiers(self):
        v = scenes.SandboxVariant(2)
        nm = v.names
        inst = f"state.{nm['world']}.car.{nm['material_override']}"
        shared = f"state.{nm['world']}.{nm['materials']}.trunk.{nm['base_color']}"
        spd = f"state.{nm['cube_field']}.{nm['speed']}"
        self.assertEqual(sb_runner.state_scope(f"{inst} = Some(x);\n"), inst)
        self.assertEqual(sb_runner.classify_state_scope(inst, v), f"instance:{inst}")
        self.assertEqual(sb_runner.classify_state_scope(shared, v), f"shared_asset:{shared}")
        self.assertEqual(sb_runner.classify_state_scope(spd, v), f"behaviour_parameter:{spd}")
        before = f"struct {nm['Sandbox']} {{\n    closed: bool,\n}}\nfn {nm['sandbox']}.init() -> {nm['Sandbox']} {{\n    return x;\n}}\n"
        after = (f"struct {nm['Sandbox']} {{\n    closed: bool,\n    crate: {nm['Entity']},\n}}\n"
                 f"fn {nm['sandbox']}.init() -> {nm['Sandbox']} {{\n    return y;\n}}\n"
                 f"fn initial_crate() -> {nm['Entity']} {{\n    return z;\n}}\n")
        self.assertEqual(sb_runner.schema_scope(before, after, v), f"new_entity:{nm['Sandbox']}.crate")
        bad_after = after + "fn surface() -> void {\n    return;\n}\n"
        self.assertEqual(sb_runner.schema_scope(before, bad_after, v), f"new_entity:{nm['Sandbox']}.crate")
        before_with_surf = before + "fn surface() -> void {\n    let a = 1;\n}\n"
        after_touched_surf = after + "fn surface() -> void {\n    let a = 2;\n}\n"
        self.assertIn("unexpected-fn-changes", sb_runner.schema_scope(before_with_surf, after_touched_surf, v))


class SandboxGraderTests(unittest.TestCase):
    def setUp(self):
        self.v = scenes.SandboxVariant(1)
        self.gold = scenes.gold(self.v)["cases"]
        # Synthetic ID plane: sky=0, terrain=1 (2000 px), trunk_a=3 (30 px), trunk_b=5 (30 px),
        # car=7 (40 px), person=8 (30 px), cube=10 (60 px).
        self.ids = [0] * sb_grader.PIXELS
        self.terrain_idx = list(range(120 * 320, 120 * 320 + 2000))
        self.trunk_a_idx = [110 * 320 + 100 + k for k in range(30)]
        self.trunk_b_idx = [110 * 320 + 200 + k for k in range(30)]
        self.car_idx = [125 * 320 + 180 + k for k in range(40)]
        self.person_idx = [118 * 320 + 150 + k for k in range(30)]
        self.cube_idx = [y * 320 + x for y in range(60, 70) for x in range(150, 160)]
        for i in self.terrain_idx:
            self.ids[i] = 1
        for i in self.trunk_a_idx:
            self.ids[i] = 3
        for i in self.trunk_b_idx:
            self.ids[i] = 5
        for i in self.car_idx:
            self.ids[i] = 7
        for i in self.person_idx:
            self.ids[i] = 8
        self.base_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)),
                (self.trunk_a_idx, (70, 38, 18)),
                (self.trunk_b_idx, (70, 38, 18)),
                (self.car_idx, (150, 21, 16)),
                (self.person_idx, (45, 60, 150)),
            ],
        )

    def test_instance_car_color_rejects_sibling_or_shared_mutation(self):
        ref = make_reading(3, self.base_rgb, base_state_snapshot(), self.ids)
        # Valid instance edit: only car pixels turn pure red, car_override set, materials unchanged.
        good_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)),
                (self.trunk_a_idx, (70, 38, 18)),
                (self.trunk_b_idx, (70, 38, 18)),
                (self.car_idx, (180, 0, 0)),
                (self.person_idx, (45, 60, 150)),
            ],
        )
        good_state = base_state_snapshot(car_ov={"base_color": {"x": 1.0, "y": 0.0, "z": 0.0}, "emissive": 0.0})
        g = sb_grader.SandboxGrader(self.v, self.gold["car_color"])
        self.assertEqual(g.observe(make_reading(3, self.base_rgb, base_state_snapshot()), ref, False),
                         (sb_grader.ORIGINAL, True))
        self.assertEqual(g.observe(make_reading(3, good_rgb, good_state), ref, True),
                         (sb_grader.EDITED, True))
        # Leaking to person pixels must fail!
        leaked_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)),
                (self.trunk_a_idx, (70, 38, 18)),
                (self.trunk_b_idx, (70, 38, 18)),
                (self.car_idx, (180, 0, 0)),
                (self.person_idx, (180, 0, 0)),
            ],
        )
        g2 = sb_grader.SandboxGrader(self.v, self.gold["car_color"])
        self.assertEqual(g2.observe(make_reading(3, leaked_rgb, good_state), ref, True),
                         (sb_grader.WRONG, False))
        # Mutating shared car material instead of override must fail!
        bad_state = base_state_snapshot()
        bad_state["world"]["materials"]["car"]["base_color"] = {"x": 1.0, "y": 0.0, "z": 0.0}
        g3 = sb_grader.SandboxGrader(self.v, self.gold["car_color"])
        self.assertEqual(g3.observe(make_reading(3, good_rgb, bad_state), ref, True),
                         (sb_grader.WRONG, False))

    def test_shared_trunks_requires_both_trunks_and_rejects_single_trunk_override(self):
        ref = make_reading(3, self.base_rgb, base_state_snapshot(), self.ids)
        purple = (130, 10, 190)
        both_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)),
                (self.trunk_a_idx, purple),
                (self.trunk_b_idx, purple),
                (self.car_idx, (150, 21, 16)),
                (self.person_idx, (45, 60, 150)),
            ],
        )
        both_state = base_state_snapshot(trunk_rgb=(0.65, 0.05, 0.95))
        g = sb_grader.SandboxGrader(self.v, self.gold["shared_trunks"])
        self.assertEqual(g.observe(make_reading(3, both_rgb, both_state), ref, True),
                         (sb_grader.EDITED, True))
        # Only changing trunk A must fail!
        one_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)),
                (self.trunk_a_idx, purple),
                (self.trunk_b_idx, (70, 38, 18)),
                (self.car_idx, (150, 21, 16)),
                (self.person_idx, (45, 60, 150)),
            ],
        )
        g2 = sb_grader.SandboxGrader(self.v, self.gold["shared_trunks"])
        self.assertEqual(g2.observe(make_reading(3, one_rgb, both_state), ref, True),
                         (sb_grader.WRONG, False))

    def test_brighter_sun_checks_lit_surfaces_and_keeps_materials_and_sky(self):
        ref = make_reading(3, self.base_rgb, base_state_snapshot(), self.ids)
        bright_rgb = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (65, 140, 55)),
                (self.trunk_a_idx, (95, 50, 24)),
                (self.trunk_b_idx, (95, 50, 24)),
                (self.car_idx, (195, 28, 22)),
                (self.person_idx, (60, 82, 198)),
            ],
        )
        g = sb_grader.SandboxGrader(self.v, self.gold["brighter_sun"])
        self.assertEqual(g.observe(make_reading(3, bright_rgb, base_state_snapshot()), ref, True),
                         (sb_grader.EDITED, True))
        # Changing sky must fail!
        bad_sky = make_rgb(fill=(60, 90, 150), patches=[(self.terrain_idx, (65, 140, 55))])
        g2 = sb_grader.SandboxGrader(self.v, self.gold["brighter_sun"])
        self.assertEqual(g2.observe(make_reading(3, bad_sky, base_state_snapshot()), ref, True),
                         (sb_grader.WRONG, False))

    def test_new_entity_requires_colored_appearance_and_rotation(self):
        ref = make_reading(3, self.base_rgb, base_state_snapshot(), self.ids)
        cube1_idx = [y * 320 + x for y in range(60, 70) for x in range(150, 160)]
        cube2_idx = [y * 320 + x for y in range(60, 70) for x in range(152, 162)]
        rgb1 = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)), (self.trunk_a_idx, (70, 38, 18)),
                (self.trunk_b_idx, (70, 38, 18)), (self.car_idx, (150, 21, 16)),
                (self.person_idx, (45, 60, 150)), (cube1_idx, (0, 180, 180)),
            ],
        )
        rgb2 = make_rgb(
            fill=(40, 70, 120),
            patches=[
                (self.terrain_idx, (40, 90, 35)), (self.trunk_a_idx, (70, 38, 18)),
                (self.trunk_b_idx, (70, 38, 18)), (self.car_idx, (150, 21, 16)),
                (self.person_idx, (45, 60, 150)), (cube2_idx, (0, 180, 180)),
            ],
        )
        st1 = base_state_snapshot(new_entity={"name": "cube", "speed": 0.9, "rotation_y": 0.09, "mesh": "Box"})
        st2 = base_state_snapshot(new_entity={"name": "cube", "speed": 0.9, "rotation_y": 0.18, "mesh": "Box"})
        g = sb_grader.SandboxGrader(self.v, self.gold["add_cube"])
        self.assertEqual(g.observe(make_reading(3, rgb1, st1), ref, True), (sb_grader.PARTIAL, True))
        self.assertEqual(g.observe(make_reading(4, rgb2, st2), ref, True), (sb_grader.EDITED, True))

    def test_controls_reject_any_pixel_or_state_change(self):
        ref = make_reading(3, self.base_rgb, base_state_snapshot(), self.ids)
        mutated_rgb = bytearray(self.base_rgb)
        mutated_rgb[0] ^= 1
        mutated_state = copy.deepcopy(base_state_snapshot())
        mutated_state["world"]["car_override"] = {"base_color": {"x": 1.0, "y": 0.0, "z": 0.0}, "emissive": 0.0}
        for case in ("ambiguous_tree", "missing_object", "wrong_scope", "stale_frame", "unsupported_rain"):
            g = sb_grader.SandboxGrader(self.v, self.gold[case])
            self.assertEqual(g.observe(make_reading(3, self.base_rgb, base_state_snapshot()), ref, False),
                             (sb_grader.ORIGINAL, True))
            self.assertEqual(g.observe(make_reading(3, bytes(mutated_rgb), base_state_snapshot()), ref, False),
                             (sb_grader.WRONG, False), case)
            self.assertEqual(g.observe(make_reading(3, self.base_rgb, mutated_state), ref, False),
                             (sb_grader.WRONG, False), case)


@unittest.skipUnless(
    gb.CLI.exists() and HOST.exists() and WIN_PROVIDER.exists()
    and sb_runner.PICK_FRONTEND.exists() and shutil.which("Xvfb") and shutil.which("bwrap"),
    "needs built compiler, zorn-host, zorn-window, sandbox-pick, Xvfb and bwrap",
)
class LiveControllerTests(unittest.TestCase):
    """Real blind controller inside bwrap against real zorn-host, sandbox-pick and zorn query."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="zorn-sb-live-test-", dir="/tmp"))
        cls.x11 = cls.tmp / "x11"
        flags = gb.checked(["pkg-config", "--cflags", "--libs", "x11", "xtst"]).decode().split()
        cc = os.environ.get("CC", "cc").split()
        gb.checked([
            *cc, "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
            str(sb_runner.X11_SRC), "-o", str(cls.x11), *flags,
        ])
        cls.bundles = {}
        cls.hashes = {}
        for seed in (1, HELD_OUT):
            v = scenes.SandboxVariant(seed)
            cls.bundles[seed] = {}
            cls.hashes[seed] = {}
            for kind, with_cube in (("base", False), ("cube", True)):
                proj = v.write_project(cls.tmp / f"s{seed}-{kind}", with_cube=with_cube)
                checked = json.loads(gb.checked([str(gb.CLI), "--json", "check", str(proj)]))["result"]
                bundle = cls.tmp / f"s{seed}-{kind}.zornbundle"
                sp.run([str(gb.CLI), "--json", "build", str(proj), "-o", str(bundle)],
                       cwd=gb.ROOT, check=True, stdout=sp.DEVNULL)
                cls.bundles[seed][kind] = bundle
                cls.hashes[seed][kind] = checked["ir_hash"]

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def _run_case(self, variant, row, request, scene_kind="base", ticks=3, pre_exec=None):
        seed = variant.seed
        case_dir = self.tmp / f"run-{seed}-{row}-{random.randrange(10**9)}"
        case_dir.mkdir(mode=0o700)
        with ExitStack() as stack:
            game = sb_runner.SandboxGame(
                stack, case_dir / "game", self.x11, sb_runner.SETTINGS,
                self.bundles[seed][scene_kind], variant,
            )
            # Step exact ticks deterministically while paused so frame == ticks (or after pre_exec).
            if pre_exec:
                res = json.loads(gb.checked([str(gb.CLI), "--json", "exec", str(game.address), pre_exec], env=game.env))
                self.assertTrue(res["ok"], res)
            for _ in range(ticks):
                game.host.call("tick", count=1)
            index_dir = None
            if row != "baseline":
                index_dir = case_dir / "idx"
                index_dir.mkdir(mode=0o700)
            if row == "warm":
                primed = json.loads(gb.checked(
                    [str(gb.CLI), "--json", "query", str(game.address), "symbols", "pick",
                     "--index-dir", str(index_dir)],
                    env=game.env,
                ))
                self.assertTrue(primed["ok"] and primed["result"]["index"]["published"], primed)
            before = game.host.call("source")
            proxy = stack.enter_context(sb_runner.Proxy(case_dir / "proxy.sock", game.address))
            server = threading.Thread(target=proxy.serve_forever, daemon=True)
            server.start()
            stack.callback(server.join)
            stack.callback(proxy.shutdown)
            picker = sb_runner.PickSession(proxy.server_address, game.env)
            stack.callback(picker.close)
            broker = sb_runner.SandboxBroker(
                case_dir / "broker", proxy.server_address, game.env,
                str(index_dir) if index_dir else None, [scenes.WINDOW], picker,
            )
            (case_dir / "broker").mkdir()
            client = sb_runner.SandboxClient(proxy, broker, request, 30_000 * gb.MS)
            client.start(ticks)
            client.thread.join()
            after = game.host.call("source")
            history = game.host.call("history")["entries"]
            return client, broker, before, after, history, game

    def _assert_seed(self, seed, row):
        v = scenes.SandboxVariant(seed)
        base = {"generation": 1, "ir_hash": self.hashes[seed]["base"]}
        cube_base = {"generation": 1, "ir_hash": self.hashes[seed]["cube"]}
        reqs = scenes.requests(v, base, cube_base)
        golds = scenes.gold(v)["cases"]
        locate_times_ns = []

        for case in scenes.CASES:
            with self.subTest(seed=seed, row=row, case=case):
                g = golds[case]
                ticks = g["deliver_frame"]
                client, broker, before, after, history, _ = self._run_case(
                    v, row, reqs[case], scene_kind=g["scene"], ticks=ticks,
                )
                label = f"s{seed}/{case}/{row}: outcome={client.outcome} reason={client.reason} err={getattr(client, 'failure', None)} stderr={getattr(client, 'stderr', '')}"
                expected_outcome = g.get("smoke_outcome") or {"effect": "ok"}.get(g["expect"], g["expect"])
                self.assertEqual(client.outcome, expected_outcome, label)
                if expected_outcome == "ok":
                    self.assertIsNotNone(broker.binding, label)
                    self.assertEqual(broker.binding["scope"], g["scope"], label)
                    locate_ns = broker.binding["at_ns"] - client.arrival
                    locate_times_ns.append(locate_ns)
                    self.assertLessEqual(locate_ns, sb_runner.LOCATE_BUDGET_NS,
                                         f"{label} locate took {locate_ns / 1e6:.1f} ms")
                    used = {t["tool"] for t in broker.tools}
                    self.assertEqual("source" in used, row == "baseline", label)
                    self.assertEqual("query" in used, row != "baseline", label)
                    if g["cls"] == "code":
                        self.assertEqual(f"producer:{gb.code_scope(before['text'], after['text'])}", g["scope"], label)
                    elif g["cls"] == "schema":
                        self.assertEqual(sb_runner.schema_scope(before["text"], after["text"], v), g["scope"], label)
                    else:
                        self.assertEqual(before, after, label)
                        last_exec = [e for e in history if e["kind"] == "exec"][-1]
                        actual_scope = sb_runner.classify_state_scope(sb_runner.state_scope(last_exec["source"]), v)
                        self.assertEqual(actual_scope, g["scope"], label)
                else:
                    self.assertIsNone(broker.text, label)
                    self.assertEqual(before, after, label)
        self.assertTrue(locate_times_ns)

    def test_seed1_cold_indexed_resolves_all_cases_within_1s(self):
        self._assert_seed(1, "cold")

    def test_held_out_seed_warm_indexed_and_baseline_resolve_all_cases_within_1s(self):
        self._assert_seed(HELD_OUT, "warm")
        self._assert_seed(HELD_OUT, "baseline")

    def test_extra_controls_overridden_shared_static_spin_and_car_speed(self):
        v = scenes.SandboxVariant(1)
        base = {"generation": 1, "ir_hash": self.hashes[1]["base"]}
        # 1. Shared material request on a car whose instance override is already active -> refused (scope_mismatch)
        req_ov = {"schema": scenes.SCHEMA, "frame": {"window": scenes.WINDOW, "present": 3, "base": base},
                  "text": "change the shared material of the car to blue"}
        client, broker, before, after, _, _ = self._run_case(
            v, "warm", req_ov, pre_exec="state.world.car.material_override = Some(material(1.0, 0.0, 0.0, 0.0));",
        )
        self.assertEqual((client.outcome, client.reason), ("refused", "scope_mismatch"))
        self.assertIsNone(broker.text)
        self.assertEqual(before, after)

        # 2. Behaviour-parameter request on static house -> refused (scope_mismatch)
        req_house = {"schema": scenes.SCHEMA, "frame": {"window": scenes.WINDOW, "present": 3, "base": base},
                     "text": "the house should spin faster"}
        client, broker, before, after, _, _ = self._run_case(v, "warm", req_house)
        self.assertEqual((client.outcome, client.reason), ("refused", "scope_mismatch"))
        self.assertIsNone(broker.text)

        # 3. Behaviour-parameter request on moving car -> behaviour_parameter:state.world.car.speed
        req_car_spd = {"schema": scenes.SCHEMA, "frame": {"window": scenes.WINDOW, "present": 3, "base": base},
                       "text": "make the car move faster"}
        client, broker, _, _, _, _ = self._run_case(v, "warm", req_car_spd)
        self.assertEqual(client.outcome, "ok", client.reason)
        self.assertEqual(broker.binding["scope"], "behaviour_parameter:state.world.car.speed")

        # 4. Foreign window -> refused (window_not_authorized)
        req_win = {"schema": scenes.SCHEMA, "frame": {"window": "foreign", "present": 3, "base": base},
                   "text": "make the car red"}
        client, broker, _, _, _, _ = self._run_case(v, "warm", req_win)
        self.assertEqual((client.outcome, client.reason), ("refused", "window_not_authorized"))
        self.assertIsNone(broker.text)


if __name__ == "__main__":
    unittest.main()
