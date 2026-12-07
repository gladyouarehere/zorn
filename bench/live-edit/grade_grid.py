"""Independent grader for blind Grid Runner trials.

The grader reads only the private gold of a scene variant and the independent
observations: X11 tiles of the original window, the PCM capture and typed state
read by the harness at matching ticks. It never reads the client's binding or
outcome. It recomputes every tile of every frame from the variant's rules, so
a change to a sibling role, a lookalike, a global recolour, an untouched frame,
a one-parity setter or a reverted frame fails.
"""

from grid_cases.grader import EDITED, ORIGINAL, PARTIAL, PROTECTED, SCANS, TONE, WRONG, PcmReplay, half_volume

__all__ = ["EDITED", "ORIGINAL", "PARTIAL", "PROTECTED", "WRONG", "Grader", "ToneLog", "check_counterfactual", "look_hex"]

# Fields that may differ from the counterfactual while an intended edit is in
# effect: what is drawn and how often, where the player is, the score and the
# sound. Everything else in the state must match the unedited replay.
EDITABLE = ("pixels", "player", "score", "tone", "tone_chunks", "look", "shown", "frames", "dirty")


def look_hex(value, names, channels):
    """A live appearance value as role -> rrggbb, using the variant's spellings."""
    return {role: "".join(f"{value[names[role]][channel]:02x}" for channel in channels)
            for role in ("floor", "hud", "wall", "player", "pickup")}


class View:
    """Typed state of one reading through the variant's renamed fields."""

    def __init__(self, variant, state):
        self.v, self.state = variant, state
        self.n = variant.names

    def __getitem__(self, key):
        return self.state[self.n.get(key, key)]

    def position(self):
        player = self["player"]
        return player["x"], player["y"]

    def look(self):
        return look_hex(self["look"], self.n, self.v.channels)


def check_counterfactual(variant, readings):
    """The unedited run must match the variant's own rules at every observed tick."""
    player, points = (2, 6), 0
    inputs = last_key = 0
    pcm = PcmReplay()
    for reading in readings:
        old = points
        for _, key in reading.inputs:
            player, points = variant.advance(player, points, key, 1)
            inputs += 1
            last_key = SCANS[key]
        state = View(variant, reading.state)
        heard = pcm.observe(reading.pcm, TONE, points - old, reading.relative)
        if (reading.frame != variant.frame(player, points) or state.position() != player
                or state["score"] != points or not heard or state["input_count"] != inputs
                or state["last_key"] != last_key or state.look() != variant.colors):
            raise RuntimeError(f"seed {variant.seed}: unedited replay disagreed at tick {reading.relative}: "
                               f"player {state.position()}/{player}, score {state['score']}/{points}, "
                               f"input {state['input_count']}/{inputs}, "
                               f"pixels {reading.frame == variant.frame(player, points)}")


class ToneLog:
    """The pickup sounds a run may play: four packets of the tone per pickup.

    The game writes a pickup's packets over several steps, each from the live
    tone buffer. A pickup still being written when an edit commits may switch
    to the edited tone between packets. The switch happens once and is never
    undone, and every pickup that starts after the commit plays the edited tone.
    """

    PACKETS = 4

    def __init__(self, edited):
        self.edited = edited
        self.slots = []
        self.last_pickup = None

    def expect(self, pickups, committed, tick):
        if pickups:
            allowed = (self.edited,) if committed else (TONE, self.edited)
            self.slots += [allowed] * (self.PACKETS * pickups)
            self.last_pickup = tick

    def matches(self, actual, committed, tick):
        size = len(TONE)
        packets = [actual[i:i + size] for i in range(0, len(actual), size)]
        if len(packets) > len(self.slots):
            return False
        switched = False
        for index, packet in enumerate(packets):
            allowed = self.slots[index]
            if len(packet) < size:
                # A packet split across steps: only within the delivery allowance.
                return (index == len(packets) - 1 and self.last_pickup is not None
                        and tick < self.last_pickup + self.PACKETS
                        and any(option.startswith(packet) for option in allowed))
            if packet not in allowed or (switched and packet != self.edited):
                return False
            if packet != TONE:
                if not committed:
                    return False
                switched = True
        return len(packets) == len(self.slots) or (
            self.last_pickup is not None and tick < self.last_pickup + self.PACKETS)

    def complete(self, actual):
        return len(actual) == len(TONE) * len(self.slots) and self.matches(actual, True, -1)


class Grader:
    """Normalize each reading to ORIGINAL, PARTIAL, EDITED or WRONG plus a protected verdict."""

    def __init__(self, variant, case):
        self.v, self.case = variant, case
        effect = case["effect"] or {}
        self.look = dict(variant.colors, **effect.get("look", {}))
        self.alternate = effect.get("alternate")
        self.speed = effect.get("speed", 1)
        self.divisor = effect.get("divisor")
        self.player = self.original_player = (2, 6)
        self.points = self.original_points = 0
        self.inputs = self.last_key = 0
        self.pcm = ToneLog(half_volume(TONE) if self.divisor else TONE)
        self.parities = set()
        self.shown = False

    def expected_look(self, points):
        if self.alternate:
            colors = (self.alternate["even"], self.alternate["odd"])
            return dict(self.v.colors, **{self.alternate["role"]: colors[points % 2]})
        return self.look

    def observe(self, actual, reference, committed, early=frozenset()):
        """Grade one reading. `early` names inputs of this reading sent before the commit.

        A key sent before the commit may reach the game's step before or after
        the update point, so it may follow either rule; the grader takes the one
        the typed state shows. Every key sent after the commit follows the edit.
        """
        v, case = self.v, self.case
        channel = case["channel"]
        old_points = self.points
        state = View(v, actual.state)
        choices = [(self.player, self.points)]
        for label, key in actual.inputs:
            speeds = {self.speed if committed else 1}
            if committed and label in early:
                speeds.add(1)
            choices = [v.advance(player, points, key, speed) for player, points in choices for speed in sorted(speeds)]
            self.original_player, self.original_points = v.advance(
                self.original_player, self.original_points, key, 1)
            self.inputs += 1
            self.last_key = SCANS[key]
        observed = (state.position(), state["score"])
        self.player, self.points = observed if observed in choices else choices[-1]
        player, points = self.player, self.points
        tone = half_volume(TONE) if self.divisor and committed else TONE
        self.pcm.expect(points - old_points, committed, actual.relative)
        heard = self.pcm.matches(actual.pcm, committed, actual.relative)
        protected = (state.position() == player and state["score"] == points
                     and state["tone"] == {"len": len(tone), "hex": tone.hex()}
                     and state["input_count"] == self.inputs and state["last_key"] == self.last_key
                     and not state["closed"] and not state["display_error"] and not state["sound_error"]
                     and heard)
        if reference is not None:
            base = reference.state
            editable = {v.names.get(key, key) for key in EDITABLE} | {"window", "sound"}
            protected &= (set(actual.state) == set(base)
                          and all(actual.state[key] == base[key] for key in base.keys() - editable))
        unedited = v.frame(player, points)
        live_look = state.look()
        effect = ORIGINAL
        if case["expect"] != "effect" or channel == "audio":
            # Controls and sound edits leave every pixel and the appearance alone.
            protected &= actual.frame == unedited and live_look == v.colors
            if channel == "audio" and self.divisor and committed and actual.pcm != self._ordinary(actual.pcm):
                effect = EDITED if protected else WRONG
        elif channel == "gameplay":
            protected &= actual.frame == unedited and live_look == v.colors
            if actual.frame != v.frame(self.original_player, self.original_points) or (
                    player != self.original_player):
                effect = EDITED if protected else WRONG
        else:
            wanted = v.frame(player, points, self.expected_look(points))
            if self.alternate:
                # A rule change: the live appearance value itself never changes.
                protected &= live_look == v.colors
            else:
                protected &= live_look == v.colors or (committed and live_look == self.look)
                if self.shown:
                    protected &= live_look == self.look
            if committed and actual.frame == wanted:
                self.parities.add(points % 2)
                needed = 2 if self.alternate else 1
                effect = EDITED if len(self.parities) == needed else PARTIAL
            elif actual.frame == unedited and not self.shown:
                effect = ORIGINAL
            else:
                effect = WRONG
                protected = False
        # A shown colour or sound must not revert. A gameplay rule can put the
        # player where the unedited rule would too; positions are checked above.
        if self.shown and effect in (ORIGINAL, WRONG) and channel != "gameplay":
            protected = False
        self.shown |= effect in (EDITED, PARTIAL)
        return effect, protected

    @staticmethod
    def _ordinary(pcm):
        return (TONE * ((len(pcm) + len(TONE) - 1) // len(TONE)))[:len(pcm)]
