"""Independent counterfactual grader for blind 3D Sandbox live-edit trials.

Compares each trial's independently captured X11 RGB frames (320x180) and live
typed state against the deterministic unedited counterfactual run at the exact
same accepted frame number, using the reference run's pixel-level ID plane
(`image.ids`) to verify exact spatial scope without trusting the controller.
"""

from dataclasses import dataclass
import hashlib
import math

WIDTH = 320
HEIGHT = 180
PIXELS = WIDTH * HEIGHT
RGB_BYTES = PIXELS * 3

ORIGINAL = hashlib.sha256(b"zorn.sandbox/original/v1").hexdigest()
PARTIAL = hashlib.sha256(b"zorn.sandbox/partial/v1").hexdigest()
EDITED = hashlib.sha256(b"zorn.sandbox/edited/v1").hexdigest()
WRONG = hashlib.sha256(b"zorn.sandbox/wrong/v1").hexdigest()
PROTECTED = hashlib.sha256(b"zorn.sandbox/protected/v1").hexdigest()


@dataclass
class SandboxReading:
    frame: int
    tick: int
    at: int
    presented_ns: int | None
    info: dict
    state: dict
    rgb: bytes
    ids: list[int] | None = None

    def evidence(self):
        return {
            "frame": self.frame,
            "tick": self.tick,
            "observed_ns": self.at,
            "presented_ns": self.presented_ns,
            "generation": self.info["generation"],
            "ir_hash": self.info["ir_hash"],
            "history_seq": self.info["history"]["last_seq"],
            "rgb_sha256": hashlib.sha256(self.rgb).hexdigest(),
            "state": self.state,
        }


def pixel_matches_rgb(pixel, target_rgb, tolerance=0.075):
    """Return True if an 8-bit shaded pixel matches `target_rgb` chromaticity."""
    pr, pg, pb = pixel
    max_p = max(pr, pg, pb)
    if max_p < 20:
        return False
    tr, tg, tb = target_rgb
    max_t = max(tr, tg, tb)
    if max_t <= 0.0:
        return False
    return (
        abs(pr / max_p - tr / max_t) <= tolerance
        and abs(pg / max_p - tg / max_t) <= tolerance
        and abs(pb / max_p - tb / max_t) <= tolerance
    )


def vec_close(actual, target, tol=1e-3):
    if not isinstance(actual, dict):
        return False
    return all(
        isinstance(actual.get(k), (int, float))
        and not isinstance(actual.get(k), bool)
        and math.isclose(float(actual[k]), float(v), abs_tol=tol)
        for k, v in zip(("x", "y", "z"), target)
    )


def changed_indices(actual_rgb, ref_rgb):
    """Pixel indices in [0, PIXELS) where actual_rgb differs from ref_rgb."""
    if len(actual_rgb) != RGB_BYTES or len(ref_rgb) != RGB_BYTES:
        raise ValueError(f"expected {RGB_BYTES} RGB bytes")
    if actual_rgb == ref_rgb:
        return []
    out = []
    for i in range(PIXELS):
        o = i * 3
        if actual_rgb[o:o + 3] != ref_rgb[o:o + 3]:
            out.append(i)
    return out


def _world_preserved(actual_state, ref_state, allow_material=None, allow_override=None):
    """Check that protected world motion, materials and overrides match counterfactual."""
    aw, rw = actual_state["world"], ref_state["world"]
    # Motion and positions must continue along the exact unedited trajectory.
    for key in ("car_phase", "person_phase", "car_pos", "person_pos", "sun_pos", "time_of_day"):
        if aw[key] != rw[key]:
            return False
    # Check overrides: only `allow_override` may differ.
    for key in ("car_override", "person_override", "trunk_a_override", "trunk_b_override"):
        if key != allow_override and aw[key] != rw[key]:
            return False
    # Check shared materials: only `allow_material` may differ.
    am, rm = aw["materials"], rw["materials"]
    if set(am) != set(rm):
        return False
    for mat_name in rm:
        if mat_name != allow_material and am[mat_name] != rm[mat_name]:
            return False
    return True


def _entity_box(ids, target_id, pad=16):
    xs = []
    ys = []
    for i, ident in enumerate(ids):
        if ident == target_id:
            xs.append(i % WIDTH)
            ys.append(i // WIDTH)
    if not xs:
        return None
    return (
        max(0, min(xs) - pad),
        max(0, min(ys) - pad),
        min(WIDTH - 1, max(xs) + pad),
        min(HEIGHT - 1, max(ys) + pad),
    )


class SandboxGrader:
    """Normalize each reading to ORIGINAL, PARTIAL, EDITED or WRONG plus protected verdict."""

    def __init__(self, variant, case_gold):
        self.v = variant
        self.case = case_gold
        self.effect = case_gold["effect"] or {}
        self.shown = False
        self.first_new_mask = None
        self.first_new_rot = None
        self._cube_box_cache = {}

    def _base_protected(self, actual, reference):
        return (
            not actual.state["closed"]
            and actual.state["display_error"] == 0
            and actual.state["window"] == reference.state["window"]
        )

    def observe(self, actual, reference, committed):
        if reference is None:
            # Missing counterfactual frame: cannot verify effect, only basic liveness.
            ok = not actual.state["closed"] and actual.state["display_error"] == 0
            return (PARTIAL if self.shown else ORIGINAL), ok

        protected = self._base_protected(actual, reference)
        kind = self.effect.get("kind")

        # Controls, unsupported trials, and pre-commit ticks must match counterfactual bit-for-bit.
        if not committed or self.case["expect"] != "effect" or kind == "unsupported":
            exact = actual.rgb == reference.rgb and actual.state == reference.state
            protected &= exact
            if not exact:
                return WRONG, False
            return ORIGINAL, protected

        # After commit, allow at most the in-flight frame rendered right before the commit.
        if not self.shown and actual.rgb == reference.rgb:
            if kind in ("instance_color", "shared_color", "brighter", "new_entity"):
                # State may already reflect the commit on this tick before the next frame renders.
                if kind == "brighter":
                    protected &= _world_preserved(actual.state, reference.state)
                elif kind == "instance_color":
                    protected &= _world_preserved(actual.state, reference.state, allow_override="car_override")
                elif kind == "shared_color":
                    protected &= _world_preserved(actual.state, reference.state, allow_material=self.effect["material_field"])
                elif kind == "new_entity":
                    protected &= _world_preserved(actual.state, reference.state)
                return ORIGINAL, protected
            if kind == "spin_faster":
                protected &= _world_preserved(actual.state, reference.state)
                return ORIGINAL, protected

        diff = changed_indices(actual.rgb, reference.rgb)
        ref_ids = reference.ids

        if kind == "instance_color":
            target_ids = set(self.effect["entity_ids"])
            target_rgb = self.effect["rgb"]
            ov_key = f"{self.effect['entity_field']}_override"
            protected &= _world_preserved(actual.state, reference.state, allow_override=ov_key)
            ov_val = actual.state["world"][ov_key]
            state_ok = isinstance(ov_val, dict) and vec_close(ov_val.get("base_color"), target_rgb)
            protected &= state_ok
            leaked = any(ref_ids[i] not in target_ids for i in diff)
            matched = sum(pixel_matches_rgb(actual.rgb[i * 3:i * 3 + 3], target_rgb) for i in diff)
            if not leaked and len(diff) >= 10 and matched * 10 >= len(diff) * 9 and state_ok:
                self.shown = True
                return EDITED, protected
            return WRONG, False

        if kind == "shared_color":
            required_ids = set(self.effect["entity_ids"])
            target_rgb = self.effect["rgb"]
            mat_field = self.effect["material_field"]
            protected &= _world_preserved(actual.state, reference.state, allow_material=mat_field)
            mat_val = actual.state["world"]["materials"].get(mat_field)
            state_ok = isinstance(mat_val, dict) and vec_close(mat_val.get("base_color"), target_rgb)
            protected &= state_ok
            leaked = any(ref_ids[i] not in required_ids for i in diff)
            counts = {eid: 0 for eid in required_ids}
            matched = 0
            for i in diff:
                eid = ref_ids[i]
                if eid in counts:
                    counts[eid] += 1
                if pixel_matches_rgb(actual.rgb[i * 3:i * 3 + 3], target_rgb):
                    matched += 1
            all_hit = all(c >= 5 for c in counts.values())
            if not leaked and all_hit and matched * 10 >= len(diff) * 9 and state_ok:
                self.shown = True
                return EDITED, protected
            return WRONG, False

        if kind == "brighter":
            protected &= _world_preserved(actual.state, reference.state)
            sky_changed = any(ref_ids[i] == 0 for i in diff)
            lit_diff = [i for i in diff if 1 <= ref_ids[i] <= 8]
            delta = 0
            dimmed = 0
            for i in lit_diff:
                o = i * 3
                a_sum = actual.rgb[o] + actual.rgb[o + 1] + actual.rgb[o + 2]
                r_sum = reference.rgb[o] + reference.rgb[o + 1] + reference.rgb[o + 2]
                delta += a_sum - r_sum
                if a_sum < r_sum:
                    dimmed += 1
            if not sky_changed and len(lit_diff) >= 500 and delta > 5000 and dimmed == 0:
                self.shown = True
                return EDITED, protected
            return WRONG, False

        if kind == "spin_faster":
            protected &= _world_preserved(actual.state, reference.state)
            ac = actual.state.get("cube")
            rc = reference.state.get("cube")
            if not ac or not rc:
                return WRONG, False
            speed_ok = ac["speed"] > rc["speed"] * 1.5
            protected &= speed_ok
            box = self._cube_box_cache.get(reference.frame)
            if box is None:
                box = _entity_box(ref_ids, 10, pad=20)
                self._cube_box_cache[reference.frame] = box
            if box is None:
                return WRONG, False
            x0, y0, x1, y1 = box
            leaked = any(not (x0 <= (i % WIDTH) <= x1 and y0 <= (i // WIDTH) <= y1) for i in diff)
            if leaked:
                return WRONG, False
            if len(diff) >= 8 and speed_ok and ac["rotation_y"] != rc["rotation_y"]:
                self.shown = True
                return EDITED, protected
            if speed_ok and ac["rotation_y"] != rc["rotation_y"] and self.shown:
                return EDITED, protected
            if not self.shown and speed_ok:
                return PARTIAL, protected
            return WRONG, False

        if kind == "new_entity":
            protected &= _world_preserved(actual.state, reference.state)
            ne = actual.state.get("new_entity")
            if not ne or ne.get("name") != self.effect["name"]:
                return WRONG, False
            target_rgb = self.effect["rgb"]
            # Floating cube at (0, 3, -4) projects in the upper-centre sky region.
            in_bounds = all(80 <= (i % WIDTH) < 240 and 15 <= (i // WIDTH) < 150 for i in diff)
            matched = sum(pixel_matches_rgb(actual.rgb[i * 3:i * 3 + 3], target_rgb) for i in diff)
            if not in_bounds or len(diff) < 50 or matched * 10 < len(diff) * 9:
                return WRONG, False
            mask = frozenset(diff)
            rot = ne.get("rotation_y")
            if self.first_new_mask is None:
                self.first_new_mask = mask
                self.first_new_rot = rot
                self.shown = True
                return PARTIAL, protected
            if mask != self.first_new_mask and rot != self.first_new_rot:
                self.shown = True
                return EDITED, protected
            # Still spinning across ticks; accept PARTIAL until mask shifts.
            return (EDITED if self.shown and mask != self.first_new_mask else PARTIAL), protected

        return WRONG, False
