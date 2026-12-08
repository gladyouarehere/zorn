#!/usr/bin/env python3
"""Generate and play a seeded Zorn maze, or verify its native blind-edit workloads."""

import argparse
from collections import Counter, deque
from contextlib import contextmanager
from dataclasses import dataclass
import errno
import hashlib
import json
import math
import os
from pathlib import Path
import random
import re
import signal
import subprocess
import sys
import tempfile

BENCH = Path(__file__).resolve().parents[1]
ROOT = BENCH.parent
sys.path.insert(0, str(BENCH))
from check_scaling import write_project_manifest
from compiler_scaling import put
import phase_trace

SCHEMA = "zorn.live-edit-corpus/v1"
SEEDS = Path(__file__).with_name("corpus-seeds")
MINIMUM_LINES = {"small": 0, "100k": 100_000, "million": 1_000_000}
SECTOR_SIZE = 8
REGION_SIZE = 12
WIDTH, HEIGHT = 16, 12
QUEUE_LENGTH = 32
ACTIONS = {"wait": 0, "east": 1, "west": 2, "north": 3, "south": 4, "rest": 5, "exit": 6}
DECLARATION = re.compile(r"(?:pub )?(fn|struct|cell) ([\w.]+)\b")
WORD = re.compile(r"[A-Za-z_]\w*(?:(?:::|\.)[A-Za-z_]\w*)?")
ENTRY_POINTS = ("game", "game.init", "game.step", "game.queue")

MATERIALS = """\
pub struct Material { glyph: u8 }
pub fn crystal() -> Material { return Material { glyph: 42 }; }
pub fn ground(tile: u32) -> Material {
    if tile == 0 { return Material { glyph: 46 }; }
    if tile == 1 { return Material { glyph: 35 }; }
    if tile == 2 { return Material { glyph: 126 }; }
    return Material { glyph: 44 };
}
"""

ENGINE = """\
import materials;
pub struct Point { x: i64, y: i64 }
pub struct Scene {
    room: usize,
    player: Point,
    score: u64,
    stamina: u8,
    upper: bool,
    lower: bool,
    frame: [u8; 192],
}

pub fn fresh(room: usize, score: u64) -> Scene {
    return Scene {
        room: room, player: Point { x: 1, y: 2 },
        score: score, stamina: 12, upper: false, lower: false, frame: [32u8; 192],
    };
}

fn tile_at(in board: [u32; 12], x: i64, y: i64) -> u32 {
    return (board[cast<usize>(y)] >> (cast<u32>(x) * 2u32)) & 3u32;
}

pub fn advance(inout s: Scene, in board: [u32; 12], action: u8, heat: u8) -> void {
    if action == 5 && s.stamina < 12 { s.stamina += 1; }
    if action == 0 || action >= 5 || s.stamina == 0 { return; }
    let mut x = s.player.x;
    let mut y = s.player.y;
    if action == 1 { x += 1; }
    else if action == 2 { x -= 1; }
    else if action == 3 { y -= 1; }
    else if action == 4 { y += 1; }
    let tile = tile_at(in board, x, y);
    if tile == 1 { return; }
    s.player = Point { x: x, y: y };
    if tile == 2 {
        if s.stamina > heat { s.stamina -= heat; }
        else { s.stamina = 0; }
    }
    if tile == 3 && s.stamina < 12 { s.stamina += 1; }
}

pub fn touching(in s: Scene, in at: Point) -> bool {
    return s.player.x == at.x && s.player.y == at.y;
}

pub fn reward(in s: Scene, base: u64) -> u64 {
    return base + cast<u64>(s.stamina);
}

pub fn exit_ready(in s: Scene) -> bool {
    return s.upper && s.lower && s.player.x == 14 && s.player.y == 2;
}

pub fn paint_ground(inout s: Scene, in board: [u32; 12]) -> void {
    for y in 0i64..12i64 {
        for x in 0i64..16i64 {
            let paint = materials::ground(tile_at(in board, x, y));
            stamp(inout s, in Point { x: x, y: y }, in paint);
        }
    }
}

pub fn stamp(inout s: Scene, in at: Point, in paint: materials::Material) -> void {
    s.frame[cast<usize>(at.y * 16 + at.x)] = paint.glyph;
}

pub fn paint_player_and_exit(inout s: Scene) -> void {
    let gate = Point { x: 14, y: 2 };
    let mut sign = materials::Material { glyph: 88 };
    if s.upper && s.lower { sign.glyph = 62; }
    stamp(inout s, in gate, in sign);
    let player = s.player;
    stamp(inout s, in player, in materials::Material { glyph: 64 });
}
"""

GAME = """\
import atlas;
import engine;
struct Game {
    scene: engine::Scene,
    destination: usize,
    restart: bool,
    inputs: [u8; 32],
    count: usize,
    cursor: usize,
}
cell game { state: Game; caps: []; }

fn game.init() -> Game {
    let mut scene = engine::fresh(0, 0);
    atlas::visit(inout scene, 0);
    return Game {
        scene: scene, destination: 0, restart: false,
        inputs: [0u8; 32], count: 0, cursor: 0,
    };
}

fn game.queue(inout s: Game, room: usize, restart: bool, commands: [u8; 32], count: usize) -> void {
    assert room < @ROOMS@usize && count <= 32usize;
    s.destination = room;
    s.restart = restart;
    s.inputs = commands;
    s.count = count;
    s.cursor = 0;
}

fn game.step(inout s: Game, dt: f64) -> void {
    if s.restart {
        s.scene = engine::fresh(s.destination, 0);
        s.restart = false;
    }
    let mut action: u8 = 0;
    if s.cursor < s.count {
        action = s.inputs[s.cursor];
        s.cursor += 1;
    }
    if action == 6 && engine::exit_ready(in s.scene) {
        s.scene = engine::fresh((s.scene.room + 1usize) % @ROOMS@usize, s.scene.score);
    }
    atlas::visit(inout s.scene, action);
}
"""


@dataclass(frozen=True)
class Room:
    number: int
    board: tuple
    xs: tuple
    rewards: tuple
    heat: int
    suffixes: tuple

    @property
    def sector(self):
        return f"sector_{self.number // SECTOR_SIZE:04d}"

    @property
    def member(self):
        return f"{self.sector}/room_{self.number:05d}.zorn"

    @property
    def visit(self):
        return f"visit_{self.number:05d}"

    def rule(self, operation, lane):
        return f"{operation}_{self.number:05d}_{self.suffixes[lane]}"


def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode("utf-8")


def digest(value):
    return hashlib.sha256(canonical(value)).hexdigest()


def rng(seed, label):
    return random.Random(int(digest([SCHEMA, seed, label]), 16))


def make_room(seed, number):
    roll = rng(seed, number)
    board = []
    for y in range(HEIGHT):
        row = []
        for x in range(WIDTH):
            if x in (0, WIDTH - 1) or y in (0, HEIGHT - 1):
                tile = 1
            elif x == 1 or y in (2, 9):
                tile = 0
            else:
                tile = roll.choice((0, 0, 0, 1, 2, 3))
            row.append(tile)
        board.append(tuple(row))
    # These adjoining heat/shelter tiles are also exercised by the recorded lower route.
    board[3] = (*board[3][:2], 2, 3, *board[3][4:])
    return Room(number, tuple(board), tuple(roll.randint(5, 11) for _ in range(2)),
                tuple(roll.randint(3, 17) for _ in range(2)), roll.randint(2, 5),
                tuple(roll.sample(("a", "b"), 2)))


def draw_rule(room, lane, changed=False):
    material = "materials::Material { glyph: 43 }" if changed else "materials::crystal()"
    return [
        f"fn {room.rule('paint', lane)}(inout s: engine::Scene, in point: engine::Point) -> void {{",
        f"    let paint = {material};",
        "    engine::stamp(inout s, in point, in paint);",
        "}",
    ]


def score_rule(room, lane, changed=False):
    return [
        f"fn {room.rule('award', lane)}(in s: engine::Scene) -> u64 {{",
        f"    return engine::reward(in s, {room.rewards[lane] + (7 if changed else 0)}u64);",
        "}",
    ]


def room_source(room):
    number = f"{room.number:05d}"
    lines = [f"fn board_{number}() -> [u32; 12] {{", "    return ["]
    for row in room.board:
        bits = sum(tile << (2 * x) for x, tile in enumerate(row))
        lines.append(f"        0x{bits:08x}u32,")
    lines += ["    ];", "}"]
    # File order does not identify which of the two same-material rules paints either lane.
    for lane in sorted(range(2), key=lambda lane: room.suffixes[lane]):
        lines += draw_rule(room, lane) + score_rule(room, lane)
    lines += [
        f"pub fn {room.visit}(inout s: engine::Scene, action: u8) -> void {{",
        f"    let board = board_{number}();",
        f"    engine::advance(inout s, in board, action, {room.heat}u8);",
        f"    let upper_at = engine::Point {{ x: {room.xs[0]}, y: 2 }};",
        f"    let lower_at = engine::Point {{ x: {room.xs[1]}, y: 9 }};",
    ]
    for lane, name in enumerate(("upper", "lower")):
        lines += [
            f"    if !s.{name} && engine::touching(in s, in {name}_at) {{",
            f"        s.score += {room.rule('award', lane)}(in s);",
            f"        s.{name} = true;",
            "    }",
        ]
    lines += ["    engine::paint_ground(inout s, in board);"]
    for lane, name in enumerate(("upper", "lower")):
        lines += [
            f"    if !s.{name} {{",
            f"        {room.rule('paint', lane)}(inout s, in {name}_at);",
            "    }",
        ]
    return lines + ["    engine::paint_player_and_exit(inout s);", "}"]


def room_count(tier):
    # Each complete room adds its own terrain, rendering and simulation rules and route.
    minimum = MINIMUM_LINES[tier]
    return math.ceil(minimum / len(room_source(make_room(0, 0)))) if minimum else 16


@dataclass(frozen=True)
class Replay:
    name: str
    room: Room
    actions: tuple
    task: str

    def public(self):
        return {"name": self.name, "room": self.room.number,
                "inputs": self.actions, "task": self.task}


def workloads(seed, rooms):
    split = rooms // 2
    roll = rng(seed, "workloads")
    upper = make_room(seed, roll.randrange(split))
    lower = make_room(seed, roll.randrange(split, rooms))
    return (
        Replay("upper-corridor", upper, ("west",) + ("east",) * (upper.xs[0] - 1),
               "Show the upper crystal as + before collection. Preserve every other tile and score."),
        Replay("lower-corridor", lower,
               ("south", "east", "east", "west", "west") + ("south",) * 6
               + ("east",) * (lower.xs[1] - 1),
               "Award seven more points for the lower crystal. Preserve movement, stamina and rendering."),
    )


def routing(imports, destinations):
    lines = [*(f"import {name};" for name in imports),
             "pub fn visit(inout s: engine::Scene, action: u8) -> void {"]
    for limit, function in destinations:
        lines += [f"    if s.room < {limit}usize {{",
                  f"        {function}(inout s, action);", "        return;", "    }"]
    return lines + ["}"]


@dataclass
class Source:
    path: str
    module: str
    declarations: list


def project_tree(directory, seed, rooms):
    """Emit the ordered manifest DAG and retain source declaration spans for indexing."""
    hashes = hashlib.sha256()
    counts = Counter()
    sources = []
    library_edges = {}

    def record(path, data):
        hashes.update(path.encode("utf-8") + b"\0" + data + b"\0")

    def source(path, module, lines):
        put(directory / path, lines)
        data = (directory / path).read_bytes()
        record(path, data)
        counts["source_bytes"] += len(data)
        counts["source_lines"] += sum(bool(line.strip()) and not line.lstrip().startswith("//") for line in lines)
        declarations = [(line_no, *match.groups()) for line_no, line in enumerate(lines, 1)
                        if (match := DECLARATION.match(line))]
        sources.append(Source(path, module, declarations))

    def manifest(name, members, dependencies):
        prefix = "modules/" if name else ""
        path = f"{prefix}{name or 'game'}.zornproj"
        data = write_project_manifest(directory / path, members,
                                      [f"{'' if name else 'modules/'}{dep}.zornproj" for dep in dependencies],
                                      name=name or None)
        record(path, data)
        counts["manifest_bytes"] += len(data)
        library_edges[name or "game"] = dependencies

    source("modules/materials/palette.zorn", "materials", MATERIALS.splitlines())
    manifest("materials", ["materials/palette.zorn"], [])
    source("modules/engine/scene.zorn", "engine", ENGINE.splitlines())
    manifest("engine", ["engine/scene.zorn"], ["materials"])

    sectors = []
    for start in range(0, rooms, SECTOR_SIZE):
        end = min(start + SECTOR_SIZE, rooms)
        members = [make_room(seed, number) for number in range(start, end)]
        name = members[0].sector
        router = f"{name}/routes.zorn"
        deps = ["engine", "materials"]
        source(f"modules/{router}", name, routing(deps, [(r.number + 1, r.visit) for r in members]))
        for room in members:
            source(f"modules/{room.member}", name, room_source(room))
        manifest(name, [router, *(r.member for r in members)], deps)
        sectors.append((end, name))

    regions = []
    for start in range(0, len(sectors), REGION_SIZE):
        group = sectors[start:start + REGION_SIZE]
        name = f"region_{start // REGION_SIZE:03d}"
        path = f"{name}/routes.zorn"
        deps = ["engine", *(sector for _, sector in group)]
        source(f"modules/{path}", name, routing(deps, [(end, f"{sector}::visit") for end, sector in group]))
        manifest(name, [path], deps)
        regions.append((group[-1][0], name))

    deps = ["engine", *(region for _, region in regions)]
    source("modules/atlas/routes.zorn", "atlas", routing(deps, [(end, f"{region}::visit") for end, region in regions]))
    manifest("atlas", ["atlas/routes.zorn"], deps)
    source("game.zorn", "", GAME.replace("@ROOMS@", str(rooms)).splitlines())
    manifest("", ["game.zorn"], ["atlas", "engine"])
    return hashes.hexdigest(), counts, sources, library_edges


def build_index(directory, sources):
    """Index typed declarations and call/type references in the generated grammar subset."""
    names = {}
    modules = {}
    for src in sources:
        local = modules.setdefault(src.module, {})
        for _, kind, name in src.declarations:
            qualified = f"{src.module}::{name}" if src.module else name
            if qualified in names:
                raise ValueError(f"duplicate generated declaration: {qualified}")
            local[name] = qualified
            names[qualified] = kind
    graph = {}
    path = directory / "index.jsonl"
    with path.open("wb") as stream:
        index_hash = hashlib.sha256()
        for src in sources:
            local = modules[src.module]
            lines = (directory / src.path).read_text(encoding="utf-8").splitlines()
            for index, (first, kind, name) in enumerate(src.declarations):
                end = src.declarations[index + 1][0] - 1 if index + 1 < len(src.declarations) else len(lines)
                qualified = local[name]
                refs = set()
                for word in WORD.findall("\n".join(lines[first - 1:end])):
                    target = local.get(word, word)
                    if target in names and target != qualified:
                        # The grammar subset uses type names and qualified calls directly.
                        # Cell member signatures mention the cell through their own names only.
                        refs.add(target)
                graph[qualified] = refs
                row = canonical({"name": qualified, "kind": kind, "file": src.path,
                                 "line": first, "last_line": end, "references": sorted(refs)})
                stream.write(row)
                index_hash.update(row)

    def reachable_from(entries):
        reachable = set()
        queue = deque(entries)
        while queue:
            name = queue.popleft()
            if name not in reachable:
                reachable.add(name)
                queue.extend(graph[name] - reachable)
        return reachable

    def subgraph(reachable):
        return {"declarations": len(reachable), "reference_edges": sum(len(graph[name]) for name in reachable),
                "rooms": sum(name.split("::")[-1].startswith("visit_") for name in reachable)}

    reachable = reachable_from(ENTRY_POINTS)
    if reachable != names.keys():
        raise ValueError(f"unreachable source declarations: {sorted(names.keys() - reachable)[:10]}")
    stats = subgraph(reachable)
    stats["from_entries"] = {entry: subgraph(reachable_from([entry])) for entry in ENTRY_POINTS}
    stats["shared_crystal_material_callers"] = sum("materials::crystal" in edges for edges in graph.values())
    return names, stats, path.stat().st_size, index_hash.hexdigest()


class IndexFailure(Exception):
    def __init__(self, source_counts):
        self.source_counts = source_counts


def generate(directory, tier, seed):
    if any(directory.iterdir()):
        raise ValueError(f"generation requires an empty directory: {directory}")
    rooms = room_count(tier)
    replays = workloads(seed, rooms)
    program_hash, counts, sources, libraries = project_tree(directory, seed, rooms)
    if counts["source_lines"] < MINIMUM_LINES[tier]:
        raise ValueError("the generated project did not reach its declared source scale")
    try:
        names, reachable, index_bytes, index_hash = build_index(directory, sources)
        if reachable["from_entries"]["game.step"]["rooms"] != rooms:
            raise ValueError("the live step cannot reach every room")
    except (ValueError, OSError) as error:
        raise IndexFailure(counts) from error
    public = [replay.public() for replay in replays]
    manifest = {
        "schema": SCHEMA, "tier": tier, "project": "game.zornproj",
        "program_sha256": program_hash, "workload_sha256": digest(public),
        "index_sha256": index_hash, "rooms": rooms, "workloads": public,
        "source_members": len(sources), "libraries": len(libraries) - 1,
        "library_edges": sum(map(len, libraries.values())),
        "generated_declarations": dict(Counter(names.values())),
        "reachable_subgraphs": reachable, "index_bytes": index_bytes, **counts,
    }
    (directory / "workload.json").write_bytes(canonical(manifest))
    return manifest, names, replays


def expected_frames(replay, *, render_edit=False, simulation_edit=False):
    """Model the input trace independently of the generated Zorn rules."""
    room = replay.room
    x, y = 1, 2
    stamina, score = 12, 0
    collected = [False, False]
    frames = []
    for action in ("wait", *replay.actions):
        dx, dy = {"east": (1, 0), "west": (-1, 0), "north": (0, -1), "south": (0, 1)}.get(action, (0, 0))
        tile = room.board[y + dy][x + dx]
        if (dx or dy) and stamina and tile != 1:
            x, y = x + dx, y + dy
            if tile == 2:
                stamina = max(0, stamina - room.heat)
            elif tile == 3:
                stamina = min(12, stamina + 1)
        if action == "rest":
            stamina = min(12, stamina + 1)
        for lane, row in enumerate((2, 9)):
            if (x, y) == (room.xs[lane], row) and not collected[lane]:
                collected[lane] = True
                bonus = 7 if simulation_edit and lane == 1 else 0
                score += room.rewards[lane] + stamina + bonus

        frame = [ord(".#~, "[tile]) for row in room.board for tile in row]
        for lane, row in enumerate((2, 9)):
            if not collected[lane]:
                frame[row * WIDTH + room.xs[lane]] = ord("+" if render_edit and lane == 0 else "*")
        frame[2 * WIDTH + 14] = ord(">" if all(collected) else "X")
        frame[y * WIDTH + x] = ord("@")
        frames.append({"room": room.number, "player": {"x": x, "y": y}, "stamina": stamina,
                       "score": score, "upper": collected[0], "lower": collected[1], "frame": frame})
    return frames


class ToolFailure(Exception):
    def __init__(self, tool, kind, message, *, limited=False, **details):
        super().__init__(message)
        self.evidence = {"tool": tool, "kind": kind, "message": message, **details}
        self.limited = limited


def cli_command(cli, args, *, env, timeout, phase_events=None):
    verb = args[0]
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            child = subprocess.Popen([cli, "--json", *(str(arg) for arg in args)], env=env,
                                     stdout=stdout, stderr=stderr, start_new_session=True)
        except OSError as error:
            limited = error.errno in {errno.ENOMEM, errno.ENOSPC, errno.EAGAIN, errno.EMFILE, errno.ENFILE}
            raise ToolFailure(verb, "launch", str(error), limited=limited) from error
        try:
            child.wait(timeout=timeout)
        except (subprocess.TimeoutExpired, KeyboardInterrupt) as error:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
            if phase_events is not None:
                stderr.seek(0)
                phase_events.extend(phase_trace.records(stderr.read().decode("utf-8", errors="replace")))
            if isinstance(error, KeyboardInterrupt):
                raise
            raise ToolFailure(verb, "timeout", f"{verb} exceeded the command timeout",
                              limited=True, timeout_seconds=timeout) from error
        stdout.seek(0)
        stderr.seek(0)
        raw = stdout.read()
        log = stderr.read().decode("utf-8", errors="replace") if phase_events is not None else stderr.read(4096).decode("utf-8", errors="replace")
        if phase_events is not None:
            phase_events.extend(phase_trace.records(log))
            log = "\n".join(line for line in log.splitlines() if not line.startswith(phase_trace.PREFIX))[:4096]
    try:
        envelope = json.loads(raw)
    except (ValueError, UnicodeError):
        envelope = {}
    if child.returncode == 0 and isinstance(envelope, dict) and envelope.get("ok") is True:
        return envelope["result"]
    error = envelope.get("error", {}) if isinstance(envelope, dict) else {}
    code = error.get("code")
    diagnostic = envelope.get("diagnostics", []) if isinstance(envelope, dict) else []
    message = error.get("message", "zorn did not return a successful JSON envelope")
    details = error.get("details", {})
    evidence = f"{message} {log} {details.get('output', '')}".lower()
    limited = (code == "E_INPUT_RESOURCE" or child.returncode == -signal.SIGKILL
               or any(term in evidence for term in ("cannot allocate memory", "out of memory",
                                                     "no space left on device", "killed signal terminated",
                                                     "memory allocation of", "response byte limit",
                                                     "request line exceeds 1 mib")))
    raise ToolFailure(verb, "limit" if limited else "error", message, limited=limited,
                      exit_code=child.returncode, code=code, stderr=log,
                      details=details, diagnostics=diagnostic[:3])


def queue(command, target, room, restart, actions):
    inputs = [ACTIONS[action] for action in actions]
    if len(inputs) > QUEUE_LENGTH:
        raise ValueError("the input trace exceeds the cell queue")
    command("call", target, "queue", room, json.dumps(restart),
            json.dumps(inputs + [0] * (QUEUE_LENGTH - len(inputs))), len(inputs))


def tick(command, target, count):
    if command("tick", target, count)["ticks_run"] != count:
        raise ValueError("the cell did not finish the requested steps")


def snapshot(command, target):
    result = command("state", target, "--path", "scene", "--limit", WIDTH * HEIGHT)
    if result.get("truncated") or len(result["value"]["frame"]) != WIDTH * HEIGHT:
        raise ValueError("the live framebuffer is incomplete")
    return result["value"]


@contextmanager
def cell(command, bundle, runtime):
    running = command("run", bundle, "--detach", "--paused", "--socket-dir", runtime,
                      "--step-deadline-ms", 60000, "--request-timeout-ms", 60000)
    try:
        yield running["id"]
    finally:
        try:
            command("stop", running["id"])
        except ToolFailure:
            # The PID comes from the successful launch in our private runtime directory.
            try:
                os.kill(running["pid"], signal.SIGTERM)
            except ProcessLookupError:
                pass
            raise


def observe(command, target, replays, *, render_edit=False, simulation_edit=False):
    outputs = {}
    for replay in replays:
        queue(command, target, replay.room.number, True, ("wait", *replay.actions))
        expected = expected_frames(replay,
                                   render_edit=render_edit and replay.name == "upper-corridor",
                                   simulation_edit=simulation_edit and replay.name == "lower-corridor")
        seen = []
        for step, view in enumerate(expected):
            tick(command, target, 1)
            actual = snapshot(command, target)
            if actual != view:
                differences = [field for field, value in view.items() if actual.get(field) != value]
                raise ValueError(f"{replay.name}, step {step}: native result differs in {differences}")
            seen.append({"frame_sha256": digest(actual["frame"]), "score": actual["score"],
                         "stamina": actual["stamina"], "player": actual["player"]})
        outputs[replay.name] = seen
    return outputs


def apply_edit(command, target, scratch, room, lane, edit, base_hash):
    lines = edit(room, lane, changed=True)
    lines[0] = lines[0].replace("fn ", f"fn {room.sector}::", 1)
    patch = scratch / "verification.zorn"
    put(patch, [f"patch game base #{base_hash} {{", *lines, "}"])
    previous = snapshot(command, target)
    applied = command("patch", target, patch, "--probation-ticks", 0)
    if applied["ir_hash"] == base_hash or applied["base_ir_hash"] != base_hash:
        raise ValueError("the committed live patch did not advance from its exact base")
    if snapshot(command, target) != previous:
        raise ValueError("the live edit changed scene state before another input")
    return applied["ir_hash"]


def verify_edits(command, target, scratch, replays, baseline, base_hash, report):
    upper, lower = replays
    after_render = apply_edit(command, target, scratch, upper.room, 0, draw_rule, base_hash)
    rendered = observe(command, target, replays, render_edit=True)
    if rendered == baseline:
        raise ValueError("the rendering edit did not change observable output")
    report["live_edits"]["rendering"] = {"ir_hash": after_render, "observations": rendered}
    after_rule = apply_edit(command, target, scratch, lower.room, 1, score_rule, after_render)
    rescored = observe(command, target, replays, render_edit=True, simulation_edit=True)
    if rescored == rendered:
        raise ValueError("the scoring edit did not change observable output")
    report["live_edits"]["simulation"] = {"ir_hash": after_rule, "observations": rescored}


def play(command, target, rooms):
    print("Collect both * crystals, then reach > and exit. Walls are #, heat is ~, shelter is ,.")
    print("w/a/s/d move, . rests, e exits, room N starts a new run at room N, q quits.")
    moves = dict(zip("wasd.e", ("north", "west", "south", "east", "rest", "exit")))
    while True:
        scene = snapshot(command, target)
        print(f"Room {scene['room']}/{rooms - 1}  score {scene['score']}  stamina {scene['stamina']}")
        frame = bytes(scene["frame"]).decode("ascii")
        print("\n".join(frame[i:i + WIDTH] for i in range(0, len(frame), WIDTH)))
        try:
            action = input("> ").strip().lower()
        except EOFError:
            return
        if action == "q":
            return
        if action.startswith("room ") and action[5:].isdecimal() and int(action[5:]) < rooms:
            queue(command, target, int(action[5:]), True, ("wait",))
            tick(command, target, 1)
        elif action in moves:
            queue(command, target, scene["room"], False, (moves[action],))
            tick(command, target, 1)
        else:
            print("Enter w/a/s/d, ., e, room N or q.")


def toolchain():
    binaries = ROOT / "compiler/target"
    default = next((candidate for candidate in (binaries / "release/zorn", binaries / "debug/zorn")
                    if candidate.is_file()), binaries / "debug/zorn")
    cli = os.environ.get("ZORN", str(default))
    host = os.environ.get("ZORN_HOST", str(ROOT / "runtime/build/zorn-host"))
    return cli, host


def run_project(directory, scratch, names, replays, args, report):
    cli, host = toolchain()
    runtime = scratch / "rt"
    runtime.mkdir(mode=0o700)
    env = dict(os.environ, ZORN_HOST=host, ZORN_RUNTIME_DIR=str(runtime), TMPDIR=str(scratch))

    def command(*args_):
        return cli_command(cli, args_, env=env, timeout=args.timeout)

    project = directory / "game.zornproj"
    bundle = scratch / "game.zornbundle"
    stage = "check"
    try:
        print(f"{report['tier']}: checking {report['source_lines']:,} source lines", file=sys.stderr, flush=True)
        checked = command("check", project)
        if checked["kind"] != "program" or checked["errors"] != 0:
            raise ValueError("the compiler did not check a complete program")
        report.update(status="checked", ir_hash=checked["ir_hash"])
        report["stages"][stage] = "passed"

        stage = "compile"
        print(f"{report['tier']}: building the full native bundle", file=sys.stderr, flush=True)
        built = command("build", project, "-o", bundle)
        manifest = json.loads((bundle / "manifest.json").read_bytes())
        if built["ir_hash"] != checked["ir_hash"] or manifest["ir_hash"] != checked["ir_hash"]:
            raise ValueError("check and native build disagree on program identity")
        functions = {name for name, kind in names.items() if kind == "fn"}
        types = {name for name, kind in names.items() if kind == "struct"}
        if functions != manifest["functions"].keys() or not types <= {t["name"] for t in manifest["types"].values()}:
            raise ValueError("the native manifest does not describe the complete generated program")
        report.update(status="compiled", compiled_declarations={
            "fn": len(manifest["functions"]), "struct": len(types), "cell": 1})
        report["stages"][stage] = "passed"

        stage = "live"
        print(f"{report['tier']}: running native input paths", file=sys.stderr, flush=True)
        with cell(command, bundle, runtime) as target:
            if args.play:
                print(f"Live target {target}, socket directory {runtime}")
                play(command, target, report["rooms"])
                report.update(status="live", live_state_bytes=manifest["state_size"])
                report["stages"][stage] = "passed"
            else:
                baseline = observe(command, target, replays)
                report.update(status="live", live_state_bytes=manifest["state_size"],
                              exercised_subsystems=["world routing", "scene state", "collision",
                                                    "heat and shelter", "collection and scoring", "tile rendering"],
                              observations=baseline)
                report["stages"][stage] = "passed"

                stage = "live_edit"
                print(f"{report['tier']}: applying and replaying both live edits", file=sys.stderr, flush=True)
                verify_edits(command, target, scratch, replays, baseline, checked["ir_hash"], report)
        if stage == "live_edit":
            report["stages"][stage] = "passed"
        return True
    except (ToolFailure, ValueError, OSError, KeyError) as error:
        if isinstance(error, ToolFailure):
            evidence = error.evidence
            limited = error.limited
        else:
            evidence = {"kind": "verification", "message": str(error)}
            limited = isinstance(error, OSError) and error.errno in (errno.ENOMEM, errno.ENOSPC)
        report["stages"][stage] = "limited" if limited else "failed"
        report["failure"] = {"stage": stage, **evidence}
        return limited and args.verify and report["tier"] != "small"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tier", choices=MINIMUM_LINES, default="small")
    parser.add_argument("--seed", type=int, help="override the default corpus seed")
    parser.add_argument("--output", type=Path, help="keep the generated project in a new or empty directory")
    parser.add_argument("--timeout", type=int, default=120, help="per-tool timeout in seconds (default: 120)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--verify", action="store_true", help="check, compile, replay and apply both live edits")
    mode.add_argument("--play", action="store_true", help="play the native game in the terminal")
    args = parser.parse_args(argv)
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    seed = args.seed if args.seed is not None else json.loads((SEEDS / "default.json").read_bytes())["seed"]
    with tempfile.TemporaryDirectory(prefix="zorn-corpus-", dir="/tmp") as work:
        scratch = Path(work)
        directory = args.output.resolve() if args.output else scratch / "source"
        try:
            directory.mkdir(parents=True, exist_ok=True)
            manifest, names, replays = generate(directory, args.tier, seed)
        except IndexFailure as error:
            print(json.dumps({"schema": SCHEMA, "tier": args.tier, "seed": seed,
                              "status": "source-generated", **error.source_counts,
                              "stages": {"source": "passed", "index": "failed"},
                              "failure": {"stage": "index", "message": str(error.__cause__)}}))
            return 1
        except (ValueError, OSError) as error:
            print(json.dumps({"schema": SCHEMA, "tier": args.tier, "seed": seed,
                              "stages": {"source": "failed"},
                              "failure": {"stage": "source", "message": str(error)}}))
            return 1
        report = {**manifest, "seed": seed, "status": "index-only",
                  "compiled_declarations": None, "live_state_bytes": None,
                  "exercised_subsystems": [], "live_edits": {},
                  "stages": {"source": "passed", "index": "passed", "check": "not_run",
                             "compile": "not_run", "live": "not_run", "live_edit": "not_run"}}
        if args.output:
            report["output"] = str(directory)
        success = True
        if args.verify or args.play:
            success = run_project(directory, scratch, names, replays, args, report)
        print(json.dumps(report, indent=2))
    return 0 if success else 1


if __name__ == "__main__":
    sys.exit(main())
