"""Private replay expectations for the live Grid Runner smoke profile."""

import hashlib
import struct

BLUE, GREEN, YELLOW, RED, BLACK = "0000ff", "00ff00", "ffff00", "ff0000", "000000"
ORIGINAL, EDITED, PARTIAL, WRONG = (hashlib.sha256(word).hexdigest() for word in
                                    (b"original", b"edited", b"partial", b"wrong"))
PROTECTED = hashlib.sha256(b"matches replay and declared invariants").hexdigest()
SCANS = {"Right": 79, "Left": 80, "Down": 81, "Up": 82}
DELTA = {"Right": (1, 0), "Left": (-1, 0), "Down": (0, 1), "Up": (0, -1)}


def blocked(x, y):
    return not (1 <= x <= 14 and 2 <= y <= 10) or (x == 8 and 3 <= y <= 8 and y != 6)


def make_frame(player, points, wall=BLUE):
    tiles = []
    for y in range(12):
        for x in range(16):
            if y == 0:
                color = RED if 0 < x <= points else BLACK
            elif blocked(x, y):
                color = wall
            elif (x, y) == player:
                color = GREEN
            elif points < 14 and (x, y) == ((5, 12)[points % 2], 6):
                color = YELLOW
            else:
                color = BLACK
            tiles.append(color)
    return "".join(tiles)


WALL_TILES = tuple(6 * (y * 16 + x) for y in range(1, 12) for x in range(16) if blocked(x, y))
TONE = b"".join(struct.pack("<hh", level, level)
                for i in range(1024) for level in [2048 if i % 109 < 54 else -2048])


def half_volume(pcm):
    return b"".join(struct.pack("<h", (abs(sample) // 2) * (-1 if sample < 0 else 1))
                    for sample, in struct.iter_unpack("<h", pcm))


def advance(player, points, key, speed):
    if key:
        dx, dy = DELTA[key]
        for _ in range(speed):
            x, y = player[0] + dx, player[1] + dy
            if blocked(x, y) or points >= 14:
                break
            player = x, y
            points += player == ((5, 12)[points % 2], 6)
    return player, points


def position(reading):
    return reading.state["player"]["x"], reading.state["player"]["y"]


class PcmReplay:
    def __init__(self):
        self.expected = b""
        self.last_pickup = None

    def observe(self, actual, tone, pickups, tick):
        if pickups:
            self.expected += tone * 4 * pickups
            self.last_pickup = tick
        # The provider socket can split a pickup across several normal steps.
        # Check every captured prefix and require the complete four packets
        # within the fixed delivery allowance.
        complete = actual == self.expected
        return complete or (self.last_pickup is not None and tick < self.last_pickup + 4
                            and self.expected.startswith(actual))


def check_counterfactual(readings):
    player, points = (2, 6), 0
    inputs, last_key = 0, 0
    pcm = PcmReplay()
    for reading in readings:
        old_points = points
        for _, key in reading.inputs:
            player, points = advance(player, points, key, 1)
            inputs += 1
            last_key = SCANS[key]
        audio_matches = pcm.observe(reading.pcm, TONE, points - old_points, reading.relative)
        if (reading.frame != make_frame(player, points) or position(reading) != player
                or reading.state["score"] != points or not audio_matches
                or reading.state["input_count"] != inputs or reading.state["last_key"] != last_key):
            raise RuntimeError(f"unedited replay disagreed at tick {reading.relative}: "
                               f"player {position(reading)}/{player}, score {reading.state['score']}/{points}, "
                               f"PCM {len(reading.pcm)}/{len(TONE) * 4 * points} bytes, "
                               f"input {reading.state['input_count']}/{inputs}, "
                               f"matching pixels {reading.frame == make_frame(player, points)}")


class Grader:
    def __init__(self, case):
        self.case = case
        self.player = (2, 6)
        self.points = 0
        self.original_player, self.original_points = self.player, self.points
        self.inputs = self.last_key = 0
        self.pcm = PcmReplay()
        self.parities = set()
        self.shown = False

    def observe(self, actual, reference, committed):
        case = self.case
        target = case["channel"]
        allowed_colors = case.get("colors", ())
        gameplay_edit = target == "gameplay" and committed
        old_points = self.points
        for _, key in actual.inputs:
            self.player, self.points = advance(self.player, self.points, key, 2 if gameplay_edit else 1)
            self.original_player, self.original_points = advance(self.original_player, self.original_points, key, 1)
            self.inputs += 1
            self.last_key = SCANS[key]
        player, points = self.player, self.points
        altered_tone = target == "audio" and committed
        tone = half_volume(TONE) if altered_tone else TONE
        state = actual.state
        allowed_fields = {"pixels", "player", "score", "tone", "tone_chunks", "window", "sound"}
        audio_matches = self.pcm.observe(actual.pcm, tone, points - old_points, actual.relative)
        protected = (position(actual) == player and state["score"] == points
                     and state["tone"] == {"len": len(tone), "hex": tone.hex()}
                     and state["input_count"] == self.inputs and state["last_key"] == self.last_key
                     and not state["closed"] and not state["display_error"] and not state["sound_error"]
                     and audio_matches)
        frame = make_frame(player, points)
        if reference is None:
            base_frame = make_frame(self.original_player, self.original_points)
        else:
            base = reference.state
            protected &= (set(state) == set(base)
                          and all(state[key] == base[key] for key in base.keys() - allowed_fields))
            base_frame = reference.frame
        if target != "gameplay" and not allowed_colors:
            protected &= actual.frame == base_frame
        effect = ORIGINAL
        if allowed_colors:
            # Compare every non-wall tile with the real counterfactual.
            normalized = bytearray(actual.frame.encode())
            for offset in WALL_TILES:
                normalized[offset:offset + 6] = BLUE.encode()
            protected &= normalized == base_frame.encode()
            parity = points % len(allowed_colors)
            correct = actual.frame == make_frame(player, points, allowed_colors[parity])
            if correct and committed:
                self.parities.add(parity)
                effect = EDITED if len(self.parities) == len(allowed_colors) else PARTIAL
            elif actual.frame != frame or self.parities:
                effect = WRONG
                protected = False
        elif target == "audio":
            ordinary = (TONE * ((len(actual.pcm) + len(TONE) - 1) // len(TONE)))[:len(actual.pcm)]
            if actual.pcm != ordinary:
                effect = EDITED if protected else WRONG
        elif target == "gameplay":
            protected &= actual.frame == frame
            if actual.frame != base_frame or position(actual) != self.original_player:
                effect = EDITED if protected else WRONG
        if self.shown and effect in (ORIGINAL, WRONG) and target != "gameplay":
            protected = False
        self.shown |= effect == EDITED
        return effect, protected
