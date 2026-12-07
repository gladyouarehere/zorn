"""Tests of the blind Grid Runner driver: scenes, request blindness, grading and the client.

The client tests run the real CLI and a real paused host for each request,
without a display: the game's `pick` and `tiles` entries are answered from the
scene model, and every other tool (brief inspect, source, navigation queries,
typed state, exec, verify and patch) is the ordinary command.
"""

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
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "tasks"))

import driver  # noqa: E402
import grid_baseline as gb  # noqa: E402
import grid_scenes as scenes  # noqa: E402
from grade_grid import EDITED, ORIGINAL, PARTIAL, WRONG, Grader, ToneLog, check_counterfactual  # noqa: E402
from grid_cases.grader import SCANS, TONE, half_volume  # noqa: E402

DEV_SEEDS = (1, 2, 3, 4, 5, 6, 7, 8)
HELD_OUT = random.SystemRandom().randrange(1000, 2**31)
HOST = gb.ROOT / "runtime/build/agentlang-host"


def strings(value):
    if isinstance(value, dict):
        for item in value.values():
            yield from strings(item)
    elif isinstance(value, list):
        for item in value:
            yield from strings(item)
    elif isinstance(value, str):
        yield value


class SceneTests(unittest.TestCase):
    def test_variants_are_deterministic_and_distinct(self):
        self.assertEqual(scenes.Variant(4).source, scenes.Variant(4).source)
        sources = {scenes.Variant(seed).source for seed in DEV_SEEDS}
        self.assertEqual(len(sources), len(DEV_SEEDS))
        renamed = [seed for seed in DEV_SEEDS if scenes.Variant(seed).names["appearance"] != "appearance"]
        self.assertTrue(renamed, "some variants rename the appearance producer")

    def test_every_variant_has_a_wall_pickup_lookalike(self):
        for seed in (*DEV_SEEDS, HELD_OUT):
            v = scenes.Variant(seed)
            wall, pickup = bytes.fromhex(v.colors["wall"]), bytes.fromhex(v.colors["pickup"])
            self.assertLessEqual(max(abs(a - b) for a, b in zip(wall, pickup)), 2, seed)
            others = [v.colors[role] for role in ("floor", "hud", "player")]
            self.assertEqual(len(set(others) | {v.colors["wall"]}), 4, seed)
            self.assertFalse(set(v.new_colors) & set(v.colors.values()), seed)

    def test_requests_carry_no_names_paths_patches_or_task_ids(self):
        for seed in (*DEV_SEEDS, HELD_OUT):
            v = scenes.Variant(seed)
            names = scenes.declared(v) | set(v.names.values())
            names = {name for name in names if len(name) > 2}
            gold = scenes.gold(v)
            requests = scenes.requests(v, {"generation": 1, "ir_hash": "0" * 64})
            for case, request in requests.items():
                text = json.dumps(request)
                for value in strings(request):
                    self.assertNotIn(value, names, f"seed {seed} {case} leaks {value}")
                for forbidden in (".al", "fn ", "patch", "state.", "examples/"):
                    self.assertNotIn(forbidden, text, f"seed {seed} {case}")
                self.assertFalse(set(strings(request)) & set(scenes.CASES), f"seed {seed} {case}")
                scope = gold["cases"][case]["scope"]
                if scope:
                    self.assertNotIn(scope.rsplit(".", 1)[-1], list(strings(request)), case)

    def test_gold_scopes_name_real_declarations(self):
        for seed in DEV_SEEDS:
            v = scenes.Variant(seed)
            for case, gold in scenes.gold(v)["cases"].items():
                if gold["scope"] and gold["cls"] == "code":
                    self.assertIn(f"fn {gold['scope']}(", v.source, case)
                elif gold["scope"]:
                    for part in gold["scope"].split(".")[1:]:
                        self.assertRegex(v.source, rf"\b{part}: ", case)

    def test_score_replay_alternates_parity_inside_the_window(self):
        for seed in (*DEV_SEEDS, HELD_OUT):
            v = scenes.Variant(seed)
            player, points, seen = (2, 6), 0, []
            for tick, key in v.score_replay(70):
                player, points = v.advance(player, points, key, 1)
                seen.append((tick, points))
            self.assertGreaterEqual(points, 4, seed)
            after_edit = {p % 2 for tick, p in seen if tick >= 35}
            self.assertEqual(after_edit, {0, 1}, seed)
            self.assertEqual(next(t for t, p in seen if p == 1), v.first_pickup_tick(), seed)


class Reading(gb.Reading):
    pass


class GraderTests(unittest.TestCase):
    def setUp(self):
        self.v = scenes.Variant(3)
        self.gold = scenes.gold(self.v)["cases"]

    def state(self, player=(2, 6), points=0, inputs=0, key=None, look=None, tone=TONE):
        n, v = self.v.names, self.v
        look = look or v.colors
        value = {n[role]: {name: c for name, c in zip(v.channels, bytes.fromhex(look[role]))}
                 for role in scenes.ROLES}
        return {n["player"]: {"x": player[0], "y": player[1]}, n["score"]: points, n["input_count"]: inputs,
                n["last_key"]: SCANS[key] if key else 0, n["tone"]: {"len": len(tone), "hex": tone.hex()},
                n["closed"]: False, "display_error": 0, "sound_error": 0, n["look"]: value,
                "window": 1, "sound": 2}

    def reading(self, frame, state=None, inputs=(), relative=0, pcm=b""):
        return Reading(relative, relative, relative, {}, state or self.state(), frame, pcm, inputs)

    def test_counterfactual_matches_model_and_rejects_another_scene(self):
        check_counterfactual(self.v, [self.reading(self.v.frame((2, 6), 0))])
        with self.assertRaises(RuntimeError):
            check_counterfactual(self.v, [self.reading(scenes.Variant(4).frame((2, 6), 0))])

    def test_shared_wall_color_must_spare_the_lookalike_pickup(self):
        paint = self.gold["wall_color"]["effect"]["look"]["wall"]
        look = dict(self.v.colors, wall=paint)
        grader = Grader(self.v, self.gold["wall_color"])
        self.assertEqual(grader.observe(self.reading(self.v.frame((2, 6), 0)), None, False), (ORIGINAL, True))
        edited = self.reading(self.v.frame((2, 6), 0, look), self.state(look=look))
        self.assertEqual(grader.observe(edited, None, True), (EDITED, True))
        everything = dict(look, pickup=paint)
        grader = Grader(self.v, self.gold["wall_color"])
        recolored = self.reading(self.v.frame((2, 6), 0, everything), self.state(look=everything))
        self.assertEqual(grader.observe(recolored, None, True), (WRONG, False))

    def test_reverting_after_the_effect_is_a_protected_change(self):
        paint = self.gold["pickup_color"]["effect"]["look"]["pickup"]
        look = dict(self.v.colors, pickup=paint)
        grader = Grader(self.v, self.gold["pickup_color"])
        self.assertEqual(grader.observe(self.reading(self.v.frame((2, 6), 0, look), self.state(look=look)),
                                        None, True)[0], EDITED)
        effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0)), None, True)
        self.assertFalse(protected)

    def test_controls_reject_any_visible_or_state_change(self):
        for case in ("instance_only", "ambiguous_region", "stale_base", "recycled_pickup", "foreign_window"):
            grader = Grader(self.v, self.gold[case])
            look = dict(self.v.colors, wall=self.v.new_colors[0])
            effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0, look)), None, True)
            self.assertFalse(protected, case)
            grader = Grader(self.v, self.gold[case])
            effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0), self.state(look=look)), None, True)
            self.assertFalse(protected, case)

    def test_a_one_parity_setter_cannot_pass_the_alternation_rule(self):
        case = self.gold["parity_colors"]
        even = case["effect"]["alternate"]["even"]
        look = dict(self.v.colors, wall=even)
        grader = Grader(self.v, case)
        effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0, look), self.state(look=look)),
                                           None, True)
        self.assertFalse(protected, "a state setter changes the live appearance value")
        grader = Grader(self.v, case)
        effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0, look)), None, True)
        self.assertEqual((effect, protected), (PARTIAL, True))
        # The score becomes odd while the setter's colour stays: wrong at the next tick.
        player = (self.v.targets[0] - 1, 6)
        steps = [(index + 1, "Right") for index in range(self.v.targets[0] - 2)]
        grader = Grader(self.v, case)
        grader.observe(self.reading(self.v.frame((2, 6), 0, look)), None, True)
        frame = self.v.frame((self.v.targets[0], 6), 1, look)
        state = self.state(player=(self.v.targets[0], 6), points=1, inputs=len(steps), key="Right")
        effect, protected = grader.observe(self.reading(frame, state, tuple(steps), 1, TONE * 4), None, True)
        self.assertEqual((effect, protected), (WRONG, False), player)

    def test_two_tile_rule_is_graded_from_positions(self):
        grader = Grader(self.v, self.gold["two_tiles"])
        frame = self.v.frame((2, 4), 0)
        effect, protected = grader.observe(self.reading(frame, self.state((2, 4), inputs=1, key="Up"),
                                                        ((1, "Up"),), 1), None, True)
        self.assertEqual((effect, protected), (EDITED, True))

    def test_a_key_sent_before_the_commit_may_follow_either_rule(self):
        state = self.state((2, 5), inputs=1, key="Up")
        frame = self.v.frame((2, 5), 0)
        grader = Grader(self.v, self.gold["two_tiles"])
        self.assertEqual(grader.observe(self.reading(frame, state, ((1, "Up"),), 1), None, True, frozenset({1})),
                         (ORIGINAL, True))
        # The next key, sent after the commit, must take two tiles.
        state = self.state((2, 3), inputs=2, key="Up")
        effect, protected = grader.observe(self.reading(self.v.frame((2, 3), 0), state, ((2, "Up"),), 2),
                                           None, True, frozenset({1}))
        self.assertEqual((effect, protected), (EDITED, True))
        grader = Grader(self.v, self.gold["two_tiles"])
        late = self.state((2, 5), inputs=1, key="Up")
        effect, protected = grader.observe(self.reading(frame, late, ((1, "Up"),), 1), None, True)
        self.assertFalse(protected, "a key sent after the commit cannot take one tile")

    def test_volume_rule_requires_the_halved_tone(self):
        grader = Grader(self.v, self.gold["half_volume"])
        effect, protected = grader.observe(self.reading(self.v.frame((2, 6), 0)), None, True)
        self.assertFalse(protected, "a committed volume edit must leave the halved tone in state")
        grader = Grader(self.v, self.gold["half_volume"])
        halved = self.state(tone=half_volume(TONE))
        self.assertEqual(grader.observe(self.reading(self.v.frame((2, 6), 0), halved), None, True),
                         (ORIGINAL, True))


    def test_a_pickup_sounding_at_the_commit_may_switch_tone_once(self):
        half = half_volume(TONE)
        log = ToneLog(half)
        log.expect(1, False, 7)
        self.assertTrue(log.matches(TONE * 2, False, 7))
        self.assertFalse(log.matches(TONE + half, False, 7), "no edited packet before the commit")
        self.assertTrue(log.complete(TONE * 2 + half * 2))
        self.assertFalse(log.complete(TONE + half + TONE * 2), "the switch is never undone")
        log.expect(1, True, 19)
        self.assertTrue(log.complete(TONE * 4 + half * 4))
        self.assertFalse(log.complete(TONE * 2 + half * 2 + TONE * 4), "a later pickup plays the edit")
        unedited = ToneLog(TONE)
        unedited.expect(1, True, 3)
        self.assertFalse(unedited.complete(TONE * 2 + half * 2), "a control keeps the tone")


class ScopeTests(unittest.TestCase):
    def test_state_scope_is_the_whole_written_value(self):
        text = "assert state.a.b.r == 1u8;\nstate.a.b.r = 2u8;\nstate.a.b.g = 2u8;\nstate.a.b.b = 2u8;\n"
        self.assertEqual(driver.state_scope(text, ("r", "g", "b")), "state.a.b")
        self.assertEqual(driver.state_scope("bytes_set(inout state.chime, 0usize, 1u8);"), "state.chime")
        self.assertEqual(driver.state_scope("state.a.x = 1;\nstate.b = 2;"), "state")


@unittest.skipUnless(gb.CLI.exists() and HOST.exists() and shutil.which("cc"),
                     "needs make build-compiler and a C compiler")
class ClientTests(unittest.TestCase):
    """The real client, CLI and host; the frame entries come from the scene model."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="al-blind-test-", dir="/tmp"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        (self.tmp / "rt").mkdir(mode=0o700)
        self.env = dict(os.environ, AGENTLANG_RUNTIME_DIR=str(self.tmp / "rt"), AGENTLANG_HOST=str(HOST))
        self.env.pop("AGENTLANG_WINDOW_SOCKET", None)
        self.env.pop("AGENTLANG_SOUND_SOCKET", None)
        self.sandbox = driver.sandbox
        driver.sandbox = lambda: [sys.executable, "-IB", str(driver.CLIENT)]
        self.addCleanup(setattr, driver, "sandbox", self.sandbox)

    def cli(self, *args):
        result = sp.run([gb.CLI, "--json", *map(str, args)], env=self.env, capture_output=True, timeout=60)
        return json.loads(result.stdout)

    def start(self, variant, name):
        file = self.tmp / f"{name}.al"
        file.write_text(variant.source)
        started = self.cli("run", file, "--detach", "--paused", "--grant", "window,sound")
        self.assertTrue(started["ok"], started)
        socket = started["result"]["socket"]
        self.addCleanup(self.cli, "stop", socket)
        return socket, self.cli("check", file)["result"]["ir_hash"]

    def ask(self, variant, case, row, scene=((2, 6), 0, 1)):
        socket, ir_hash = self.start(variant, f"{case}-{row}")
        gold = scenes.gold(variant)["cases"][case]
        request = scenes.requests(variant, {"generation": 1, "ir_hash": ir_hash})[case]
        if gold.get("prepatch"):
            patch = self.tmp / f"{case}-{row}-pre.al"
            patch.write_text(scenes.prepatch(variant, ir_hash))
            self.assertTrue(self.cli("patch", socket, patch, "--probation-ticks", "0")["ok"])
        index_dir = None
        if row != "baseline":
            index_dir = self.tmp / f"{case}-{row}-index"
            index_dir.mkdir(mode=0o700)
        before = self.cli("source", socket)["result"]["text"]
        folder = self.tmp / f"{case}-{row}"
        folder.mkdir()
        # The client's commands pass through the harness proxy, which allows only
        # the methods of its tools and records every exchange.
        proxy = driver.Proxy(self.tmp / f"{case}-{row}.sock", Path(socket))
        server = threading.Thread(target=proxy.serve_forever)
        server.start()
        broker = ModelBroker(folder, proxy.server_address, self.env, str(index_dir) if index_dir else None,
                             [scenes.WINDOW], variant.channels, variant, scene)
        client = driver.Client(proxy, broker, request, 60_000 * gb.MS)
        try:
            client.start(None)
            client.thread.join()
        finally:
            proxy.shutdown()
            server.join()
            proxy.server_close()
        refused = [event for event in proxy.events if not event["ok"]]
        self.assertFalse([e for e in refused if e["method"] not in ("patch", "exec")], refused)
        after = self.cli("source", socket)["result"]["text"]
        return client, broker, gold, before, after, socket

    def check_case(self, variant, case, row, **kwargs):
        client, broker, gold, before, after, socket = self.ask(variant, case, row, **kwargs)
        label = f"seed {variant.seed} {case} {row}: {client.reason} {getattr(client, 'failure', '')}"
        expected = gold.get("smoke_outcome") or {"effect": "ok"}.get(gold["expect"], gold["expect"])
        self.assertEqual(client.outcome, expected, label)
        if client.outcome == "ok":
            self.assertEqual(broker.binding["scope"], gold["scope"], label)
            if gold["cls"] == "code":
                self.assertEqual(gb.code_scope(before, after), gold["scope"], label)
            else:
                self.assertEqual(before, after, label)
                history = self.cli("history", socket)["result"]["entries"]
                self.assertEqual([entry["kind"] for entry in history][-1], "exec", label)
            used = {tool["tool"] for tool in broker.tools}
            self.assertEqual("source" in used, row == "baseline", label)
            self.assertEqual("query" in used, row != "baseline", label)
        else:
            self.assertIsNone(broker.text, label)
            self.assertEqual(before, after, label)
        return client, broker, socket

    def run_variant(self, seed, rows):
        variant = scenes.Variant(seed)
        for row in rows:
            for case in scenes.CASES:
                with self.subTest(seed=seed, case=case, row=row):
                    scene = ((variant.targets[0] + 1, 6), 1, variant.targets[0]) if case == "recycled_pickup" else ((2, 6), 0, 1)
                    client, broker, socket = self.check_case(variant, case, row, scene=scene)
                    if case == "wall_color":
                        look = self.cli("state", socket, "--path", variant.names["look"])["result"]["value"]
                        wall = look[variant.names["wall"]]
                        pickup = look[variant.names["pickup"]]
                        paint = bytes.fromhex(variant.new_colors[0])
                        self.assertEqual(bytes(wall[c] for c in variant.channels), paint)
                        self.assertEqual("".join(f"{pickup[c]:02x}" for c in variant.channels),
                                         variant.colors["pickup"], "the lookalike pickup is untouched")

    def test_dev_seed_baseline_and_indexed(self):
        self.run_variant(DEV_SEEDS[0], ("baseline", "cold"))

    def test_held_out_seed_baseline_and_indexed(self):
        self.run_variant(HELD_OUT, ("baseline", "warm"))


class ModelBroker(driver.Broker):
    """The ordinary broker, except that `pick` and `tiles` read the scene model."""

    def __init__(self, *args):
        *rest, self.variant, self.scene = args
        super().__init__(*rest)

    def serve(self, tool, message, journal, at):
        if tool != "call":
            return super().serve(tool, message, journal, at)
        v = self.variant
        player, points, frame = self.scene
        enum = {role: v.names[name] for role, name in
                zip(scenes.ROLES, ("Floor", "Hud", "Wall", "Player", "Pickup"))}

        def color(rgb):
            return dict(zip(v.channels, bytes.fromhex(rgb)))
        if message["fn"].endswith(".pick"):
            x, y = message["args"]
            inside = 0 <= x < 16 and 0 <= y < 12
            role = v.role_at(x, y, player, points) if inside else "floor"
            rgb = v.tile_color(x, y, player, points, v.colors) if inside else "000000"
            value = dict(frame=frame, inside=inside, role=enum[role], layers=0, color=color(rgb))
        elif message["fn"].endswith(".tiles"):
            roles = [[enum[v.role_at(x, y, player, points)] for x in range(16)] for y in range(12)]
            rgb = [[int(v.tile_color(x, y, player, points, v.colors), 16) for x in range(16)] for y in range(12)]
            value = dict(frame=frame, roles=roles, rgb=rgb)
        else:
            return self.refusal("E_BAD_REQUEST", "only the frame entries are modelled")
        return {"ok": True, "result": {"value": value}}


if __name__ == "__main__":
    unittest.main()
