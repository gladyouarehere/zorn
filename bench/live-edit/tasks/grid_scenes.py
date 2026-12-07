"""Deterministic Grid Runner scene variants, blind requests and private gold.

A seed selects one variant of `examples/grid-runner/game.al`: renamed types,
fields, enum variants, functions and cell, a different divider column and
pickup columns, and different colours, always with a wall/pickup lookalike.
Comments are removed, because the canonical source keeps them.

`requests(variant)` returns what the no-model client may see: an observed
frame (window label, presentation number, published generation and IR hash),
a selected point, region or output, the colour seen there, a typed operation
and the requested scope. `gold(variant)` holds what only the grader may see:
the renamed identifiers, the expected edit class and scope, the replay, the
tick at which the request arrives and the expected effect.
"""

import hashlib
import json
import random
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
BASE_GAME = ROOT / "examples/grid-runner/game.al"
SCHEMA = "agentlang.blind-edit/v1"
WINDOW = "visible"
TICK_MS = 100

# Renamed identifiers. The first spelling is the original. `pick`, `tiles`, the
# `Pick` and `Tiles` types and their fields are the game's frame-classification
# interface (the stand-in for a §8.8 frame view) and keep their spelling, as do
# hooks, externs, capability names and locals.
POOLS = {
    "game": ["game", "arcade", "maze", "runner"],
    "Game": ["Game", "World", "Board", "Court"],
    "Role": ["Role", "Layer", "Kind", "Part"],
    "Floor": ["Floor", "Ground", "Blank"],
    "Hud": ["Hud", "Meter", "Banner"],
    "Wall": ["Wall", "Barrier", "Brick"],
    "Player": ["Player", "Hero", "Avatar"],
    "Pickup": ["Pickup", "Coin", "Gem", "Prize"],
    "Color": ["Color", "Shade", "Paint", "Tint"],
    "Look": ["Look", "Palette", "Skin", "Theme"],
    "Scene": ["Scene", "View", "Snapshot"],
    "floor": ["floor", "ground_tint", "base_tint"],
    "hud": ["hud", "meter_tint", "banner"],
    "wall": ["wall", "bricks", "barrier_tint"],
    "player": ["player", "hero", "avatar_at"],
    "pickup": ["pickup", "coin_tint", "prize"],
    "pixels": ["pixels", "canvas", "framebuf"],
    "tone": ["tone", "chime", "beep"],
    "score": ["score", "points", "coins"],
    "input_count": ["input_count", "presses", "key_count"],
    "last_key": ["last_key", "recent_key"],
    "tone_chunks": ["tone_chunks", "pending_chunks", "chime_left"],
    "look": ["look", "palette", "skin", "style"],
    "shown": ["shown", "last_scene", "presented"],
    "frames": ["frames", "presents", "frame_count"],
    "dirty": ["dirty", "needs_draw"],
    "closed": ["closed", "finished_flag"],
    "player_start": ["player_start", "spawn_point"],
    "movement_speed": ["movement_speed", "stride", "steps_per_press", "pace"],
    "default_look": ["default_look", "initial_look", "base_palette"],
    "blocked": ["blocked", "solid", "is_wall"],
    "target_x": ["target_x", "prize_x", "goal_column"],
    "move_player": ["move_player", "walk", "step_hero"],
    "appearance": ["appearance", "current_look", "palette_now", "styling"],
    "scene_now": ["scene_now", "capture_scene", "view_now"],
    "role_bit": ["role_bit", "layer_mask", "kind_bit"],
    "layers_at": ["layers_at", "cover_at", "stack_at"],
    "top_role": ["top_role", "front_layer", "visible_kind"],
    "role_color": ["role_color", "paint_for", "tint_of"],
    "same_color": ["same_color", "equal_paint"],
    "same_look": ["same_look", "equal_palette"],
    "draw": ["draw", "render", "paint_frame"],
    "close_game": ["close_game", "shutdown", "finish"],
    "read_input": ["read_input", "poll_keys", "handle_keys"],
    "play_tone": ["play_tone", "sound_out", "chirp"],
    "show": ["show", "refresh", "present_frame"],
}
CHANNELS = [("r", "g", "b"), ("red", "green", "blue"), ("cr", "cg", "cb")]
# Colours that read clearly on screen. Lookalike pickups copy the wall colour
# exactly or differ by two in one channel, which a person cannot tell apart.
PALETTE = ["0000ff", "00ff00", "ff0000", "ffff00", "ff00ff", "00ffff", "ff8000", "8000ff",
           "0080ff", "80ff00", "ff0080", "c0c0c0", "008080", "804000"]
NEW_COLORS = ["8b4513", "800080", "ffa500", "2e8b57", "ff69b4", "4682b4", "daa520", "708090"]
FLOORS = ["000000", "101010", "202020"]
ROLES = ("floor", "hud", "wall", "player", "pickup")
KEYS = {"Right": (1, 0), "Left": (-1, 0), "Down": (0, 1), "Up": (0, -1)}
VERTICAL = [[2, "Up"], [5, "Up"], [7, "Up"], [9, "Up"], [11, "Down"], [13, "Down"], [15, "Down"],
            [17, "Up"], [19, "Up"], [21, "Down"], [23, "Down"], [25, "Down"], [27, "Down"],
            [29, "Up"], [31, "Up"], [33, "Up"], [35, "Up"], [37, "Down"], [39, "Up"], [41, "Down"],
            [43, "Down"], [45, "Down"], [47, "Up"], [49, "Up"], [51, "Down"], [53, "Down"],
            [55, "Up"], [57, "Up"], [59, "Down"], [61, "Down"], [63, "Up"], [65, "Up"]]
# The same keys after forty idle ticks: a region selection stays on the
# observed frame while the client resolves it, even on a loaded host.
LATE = [[tick + 40, key] for tick, key in VERTICAL]
CASES = ("wall_color", "pickup_color", "parity_colors", "half_volume", "two_tiles", "ambiguous_region",
         "instance_only", "stale_base", "recycled_pickup", "foreign_window", "hand_clap")


def _hex(rgb):
    return "".join(f"{c:02x}" for c in rgb)


def _rgb(text):
    return tuple(bytes.fromhex(text))


def _tokens(text):
    return set(re.findall(r"\b[A-Za-z_]\w*\b", text))


def _strip_comments(text):
    return "\n".join(line for line in (re.sub(r"\s*//.*$", "", raw) for raw in text.splitlines())
                     if line.strip()) + "\n"


class Variant:
    """One deterministic scene: source text, map, colours and identifier names."""

    def __init__(self, seed, base_text=None):
        self.seed = seed
        rng = random.Random(f"grid-scene/{seed}")
        text = _strip_comments(base_text if base_text is not None else BASE_GAME.read_text())
        original = _tokens(text)
        names = {}
        used = set(original)
        for key in sorted(POOLS):
            choices = [name for name in POOLS[key] if name == key or name not in used]
            names[key] = rng.choice(choices)
            used.add(names[key])
        channels = rng.choice(CHANNELS)
        if channels != CHANNELS[0] and set(channels) & (used - {"r", "g", "b"}):
            channels = CHANNELS[0]
        for old, new in zip(CHANNELS[0], channels):
            names[old] = new
        self.names = names
        self.channels = channels
        self.divider = rng.choice([7, 8, 9])
        self.targets = (rng.choice([x for x in (4, 5, 6) if x < self.divider]),
                        rng.choice(range(self.divider + 3, 14)))
        wall, hud, player = rng.sample(PALETTE, 3)
        if rng.random() < 0.5:
            pickup = wall
        else:
            channel = rng.randrange(3)
            values = list(_rgb(wall))
            values[channel] = values[channel] - 2 if values[channel] >= 2 else values[channel] + 2
            pickup = _hex(values)
        self.colors = {"floor": rng.choice(FLOORS), "hud": hud, "wall": wall, "player": player,
                       "pickup": pickup}
        fresh = [c for c in NEW_COLORS if c not in self.colors.values()]
        self.new_colors = rng.sample(fresh, 3)
        self.wall_tile = rng.choice([(0, y) for y in range(2, 11)] + [(15, y) for y in range(2, 11)]
                                    + [(self.divider, y) for y in (3, 4, 8)])
        self.source = self._render(text)

    def _render(self, text):
        look = ",\n".join(f"        {role}: rgb({', '.join(str(c) for c in _rgb(self.colors[role]))})"
                          for role in ROLES)
        text, count = re.subn(r"(fn default_look\(\) -> Look \{\s*return Look \{\n)[\s\S]*?(\n\s*\};)",
                              lambda m: m[1] + look + "," + m[2], text)
        assert count == 1, "default appearance not found"
        text, count = re.subn(r"x == 8 && y >= 3", f"x == {self.divider} && y >= 3", text)
        assert count == 1, "divider not found"
        text, count = re.subn(r"(fn target_x\(score: u32\) -> i64 \{\s*if score % 2 == 0 \{\s*return )5"
                              r"(;\s*\}\s*return )12(;)",
                              lambda m: f"{m[1]}{self.targets[0]}{m[2]}{self.targets[1]}{m[3]}", text)
        assert count == 1, "pickup columns not found"
        mapping = {old: new for old, new in self.names.items() if old != new}
        return re.sub(r"\b[A-Za-z_]\w*\b", lambda m: mapping.get(m[0], m[0]), text)

    # --- Facts of the running scene, used by the grader and the request builder.

    def blocked(self, x, y):
        return not (1 <= x <= 14 and 2 <= y <= 10) or (x == self.divider and 3 <= y <= 8 and y != 6)

    def pickup_at(self, points):
        return (self.targets[points % 2], 6) if points < 14 else None

    def role_at(self, x, y, player, points):
        if y == 0:
            return "hud"
        if self.blocked(x, y):
            return "wall"
        if (x, y) == tuple(player):
            return "player"
        if (x, y) == self.pickup_at(points):
            return "pickup"
        return "floor"

    def tile_color(self, x, y, player, points, look):
        role = self.role_at(x, y, player, points)
        if role == "hud":
            return look["hud"] if 0 < x <= points else look["floor"]
        return look[role]

    def frame(self, player, points, look=None):
        look = look or self.colors
        return "".join(self.tile_color(x, y, player, points, look) for y in range(12) for x in range(16))

    def advance(self, player, points, key, speed):
        if key:
            dx, dy = KEYS[key]
            for _ in range(speed):
                if points >= 14:
                    break
                x, y = player[0] + dx, player[1] + dy
                if self.blocked(x, y):
                    break
                player = (x, y)
                if player == self.pickup_at(points):
                    points += 1
        return player, points

    def score_replay(self, ticks):
        """Shuttle between the two pickup columns, one press every second tick."""
        replay, player, points, tick = [], (2, 6), 0, 2
        while tick <= ticks:
            goal = self.pickup_at(points)
            if goal is None:
                break
            key = "Right" if goal[0] > player[0] else "Left"
            replay.append([tick, key])
            player, points = self.advance(player, points, key, 1)
            tick += 2
        return replay

    def first_pickup_tick(self):
        return 2 * (self.targets[0] - 2)

    def collect_replay(self):
        """Collect the first pickup, take one more step and stop.

        The pickup then waits in the other column, and the floor shows where it
        was seen for the rest of the run.
        """
        return [[2 * (step + 1), "Right"] for step in range(self.targets[0] - 1)]


def requests(variant, base):
    """The blind input of each case. `base` is the generation and IR hash at launch."""
    v = variant
    frame = {"window": WINDOW, "present": 1, "base": base}
    wall_at = {"x": v.wall_tile[0], "y": v.wall_tile[1]}
    pickup_at = {"x": v.targets[0], "y": 6}
    shown = {"at": wall_at, "rgb": v.colors["wall"]}
    paint, even, odd = v.new_colors
    out = {
        "wall_color": dict(frame=frame, select=shown, operation={"kind": "set_color", "rgb": paint},
                           scope="shared"),
        "pickup_color": dict(frame=frame, select={"at": pickup_at, "rgb": v.colors["pickup"]},
                             operation={"kind": "set_color", "rgb": paint}, scope="shared"),
        "parity_colors": dict(frame=frame, select=shown,
                          operation={"kind": "alternate_color", "even": even, "odd": odd,
                                     "parity_of": {"at": {"x": 1, "y": 0}}},
                          scope="rule"),
        "half_volume": dict(frame=frame, select={"output": "audio", "event": "collect"},
                       operation={"kind": "scale_volume", "divisor": 2}, scope="shared"),
        "two_tiles": dict(frame=frame, select={"input": "arrow_keys"},
                       operation={"kind": "step_multiplier", "tiles": 2, "stop_at_walls": True},
                       scope="rule"),
        "ambiguous_region": dict(frame=frame, select={"region": {"x": 2, "y": 6, "width": v.targets[0] - 1,
                                                          "height": 1}},
                          operation={"kind": "set_color", "rgb": paint}, scope="shared"),
        "instance_only": dict(frame=frame, select=shown, operation={"kind": "set_color", "rgb": paint},
                         scope="instance"),
        "stale_base": dict(frame=frame, select=shown, operation={"kind": "set_color", "rgb": paint},
                           scope="shared"),
        "recycled_pickup": dict(frame=frame, select={"at": pickup_at, "rgb": v.colors["pickup"]},
                         operation={"kind": "set_color", "rgb": paint}, scope="shared"),
        "foreign_window": dict(frame=dict(frame, window="another"), select=shown,
                        operation={"kind": "set_color", "rgb": paint}, scope="shared"),
        "hand_clap": dict(frame=frame, select={"output": "audio", "event": "collect"},
                            operation={"kind": "play_recording", "recording": "hand clap"},
                            scope="shared"),
    }
    return {case: {"schema": SCHEMA, **request} for case, request in out.items()}


def gold(variant):
    """Private expectations: only the independent harness and grader read these."""
    v, n = variant, variant.names
    paint, even, odd = v.new_colors
    look = n["look"]
    score = dict(replay="score", deliver_tick=0)
    cases = {
        "wall_color": dict(score, cls="state", channel="pixel", expect="effect",
                           scope=f"state.{look}.{n['wall']}", effect={"look": {"wall": paint}}),
        # The vertical replay never collects the pickup, so it stays where it was seen.
        "pickup_color": dict(score, replay="vertical", cls="state", channel="pixel", expect="effect",
                             scope=f"state.{look}.{n['pickup']}", effect={"look": {"pickup": paint}}),
        "parity_colors": dict(score, cls="code", channel="pixel", expect="effect", scope=n["appearance"],
                          effect={"alternate": {"role": "wall", "even": even, "odd": odd}}),
        "half_volume": dict(score, cls="state", channel="audio", expect="effect", scope=f"state.{n['tone']}",
                       effect={"divisor": 2}),
        "two_tiles": dict(replay="vertical", deliver_tick=0, cls="code", channel="gameplay", expect="effect",
                       scope=n["movement_speed"], effect={"speed": 2}),
        "ambiguous_region": dict(score, replay="late", cls="state", channel="pixel", expect="ambiguous", scope=None, effect=None),
        "instance_only": dict(score, cls="state", channel="pixel", expect="refused", scope=None, effect=None),
        "stale_base": dict(score, cls="state", channel="pixel", expect="refused", scope=None, effect=None,
                           prepatch=True),
        # Delivered once the pickup is collected and the player has walked on:
        # the selected pixel shows the floor until the run ends.
        "recycled_pickup": dict(replay="collect", deliver_tick=2 * v.targets[0], cls="state",
                         channel="pixel", expect="refused", scope=None, effect=None),
        "foreign_window": dict(score, cls="state", channel="pixel", expect="refused", scope=None, effect=None),
        "hand_clap": dict(score, cls="state", channel="audio", expect="effect", scope=f"state.{n['tone']}",
                            effect={"recording": True}, smoke_outcome="unsupported"),
    }
    return {"seed": v.seed, "names": dict(n), "divider": v.divider, "targets": list(v.targets),
            "colors": dict(v.colors), "source_sha256": hashlib.sha256(v.source.encode()).hexdigest(),
            "cases": cases}


def prepatch(variant, ir_hash):
    """An invisible published change: one added function, applied before a stale request."""
    name = "unused_marker"
    while name in variant.source:
        name += "_x"
    return f"patch {variant.names['game']} base #{ir_hash} {{\nfn {name}() -> i64 {{\n    return 7;\n}}\n}}\n"


def declared(variant):
    """Every declared identifier of the variant, for leak checks."""
    return set(re.findall(r"(?m)^(?:fn|struct|enum|cell) ([A-Za-z_][\w.]*)", variant.source)) | set(
        re.findall(r"(?m)^    ([A-Za-z_]\w*)(?::|,$)", variant.source))


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode() + b"\n"
