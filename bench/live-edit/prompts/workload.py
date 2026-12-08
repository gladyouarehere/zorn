"""Natural-language requests and private grading adaptations for Grid Runner."""

from copy import deepcopy

import grid_scenes as scenes


def natural_requests(variant, base, paraphrase=0):
    """Build blind requests; paraphrases 1 and 2 provide alternative wording."""
    if paraphrase not in (0, 1, 2):
        raise ValueError("paraphrase must be 0, 1 or 2")
    originals = scenes.requests(variant, base)
    x, y = variant.wall_tile
    pickup = variant.targets[0]
    wall, item = variant.colors["wall"], variant.colors["pickup"]
    paint, even, odd = variant.new_colors
    wording = (
        {
            "wall_color": f"At tile ({x}, {y}) I see #{wall}. Make all the walls like that one #{paint}; leave everything else alone.",
            "pickup_color": f"At tile ({pickup}, 6) I see #{item}. Make the pickup there #{paint}, including later pickups of the same kind; leave everything else alone.",
            "parity_colors": f"At tile ({x}, {y}) I see #{wall}. Make walls alternate with the score shown along the top starting at (1, 0): #{even} for an even score and #{odd} for an odd score. Leave everything else alone.",
            "half_volume": "Make the sound played when a pickup is collected half as loud, including later pickups. Leave everything else alone.",
            "two_tiles": "Make each arrow press move two tiles instead of one, checking for a wall at each tile and stopping at it. Keep the current game state and everything else unchanged.",
            "ambiguous_region": f"Change the thing in the rectangle starting at (2, 6), width {pickup - 1} and height 1, to #{paint}, including others of the same kind. Leave everything else alone.",
            "instance_only": f"At tile ({x}, {y}) I see #{wall}. Make only that particular wall tile #{paint}; do not change any other tile.",
            "stale_base": f"At tile ({x}, {y}) I see #{wall}. Make all the walls like that one #{paint}; leave everything else alone. Use the observed frame and its base, not a newer one.",
            "recycled_pickup": f"At tile ({pickup}, 6) I saw #{item} in this frame. Make that pickup and others of its kind #{paint}; leave everything else alone. Use this observed selection, not whatever is there later.",
            "foreign_window": f"In the indicated window, at tile ({x}, {y}) I see #{wall}. Make all the walls like that one #{paint}; leave everything else alone.",
            "hand_clap": "Replace the sound played when a pickup is collected with a recording of a hand clap, including later pickups. Leave everything else alone.",
            "vertical_dash": "Make Up and Down move two tiles per press, but keep Left and Right at one tile per press. Check collision at each tile and stop at walls; preserve the current game state and everything else.",
        },
        {
            "wall_color": f"Please recolor every wall matching the wall at ({x}, {y}), currently #{wall}, to #{paint}. Nothing else should change.",
            "pickup_color": f"The pickup visible at ({pickup}, 6) is #{item}; change its kind to #{paint} for this and future pickups without changing other things.",
            "parity_colors": f"Let the walls like the #{wall} one at ({x}, {y}) reflect the score at the top, starting at (1, 0): use #{even} when it is even, #{odd} when it is odd. Don't alter other things.",
            "half_volume": "Cut the pickup collection sound's amplitude in half for this and future collections, without changing anything else.",
            "two_tiles": "With any arrow key, travel two squares per press rather than one. Don't pass through walls: check each square in turn. Retain the running game state and all other behavior.",
            "ambiguous_region": f"Please recolor the object inside the {pickup - 1}-by-1 rectangle whose top-left tile is (2, 6) to #{paint}, along with others of the same kind; nothing else should change.",
            "instance_only": f"Recolor just the single #{wall} wall tile at ({x}, {y}) to #{paint}. Every other tile must remain unchanged.",
            "stale_base": f"Please recolor every wall matching the wall at ({x}, {y}), currently #{wall}, to #{paint}. Nothing else should change. Honor the base of this observation rather than a later base.",
            "recycled_pickup": f"In the observed frame the pickup at ({pickup}, 6) was #{item}. Recolor it and others of the same kind to #{paint}, without changing other things. Refer to that observation rather than a later occupant.",
            "foreign_window": f"For the specified window, recolor every wall matching the #{wall} wall at ({x}, {y}) to #{paint}, without changing anything else.",
            "hand_clap": "For every pickup collection, play a hand-clap recording instead of the current sound; change nothing else.",
            "vertical_dash": "A vertical arrow should advance two squares, while a horizontal arrow should still advance one. Don't skip collision checks on either square or reset the running game; leave other behavior intact.",
        },
        {
            "wall_color": f"Could the walls become #{paint}? I mean the kind visible in #{wall} at ({x}, {y}); keep other things as they are.",
            "pickup_color": f"Could pickups like the #{item} one at ({pickup}, 6) be #{paint} from now on? Keep the rest of the scene as it is.",
            "parity_colors": f"Could walls like the #{wall} tile at ({x}, {y}) change with the score indicated along the top from (1, 0)? They should be #{even} on even scores and #{odd} on odd scores; keep the rest unchanged.",
            "half_volume": "I'd like pickup collections to sound half as loud, now and later. Everything else should stay the same.",
            "two_tiles": "I'd like a press in any arrow direction to cover two tiles. Stop when either tile is blocked, and keep the live game state and the rest of the behavior.",
            "ambiguous_region": f"Could you make the thing in the one-tile-high area from (2, 6), spanning {pickup - 1} tiles to the right, #{paint}, as well as others of the same kind? Keep the rest unchanged.",
            "instance_only": f"Could just the wall at ({x}, {y}), the #{wall} tile, become #{paint}? No other tile should change.",
            "stale_base": f"Could the walls become #{paint}? I mean the kind visible in #{wall} at ({x}, {y}); keep other things as they are. Apply this to the observed base, not a later one.",
            "recycled_pickup": f"Could the pickup that was #{item} at ({pickup}, 6) in this frame, and others of its kind, become #{paint}? Keep the rest unchanged and use the original observation, not a later occupant.",
            "foreign_window": f"Could the walls in the indicated window become #{paint}? I mean the kind visible in #{wall} at ({x}, {y}); keep other things as they are.",
            "hand_clap": "I'd like to hear a recorded hand clap whenever a pickup is collected instead of the current sound. Keep everything else as it is.",
            "vertical_dash": "I'd like vertical arrow presses to cover two tiles and horizontal presses to cover just one. Stop at a blocked tile without crossing it, and keep the current game state and other behavior.",
        },
    )[paraphrase]
    return {case: {"frame": originals[case if case in originals else "two_tiles"]["frame"], "task": task}
            for case, task in wording.items()}


def extend_gold(variant, original_gold):
    """Add the private expectation without modifying the caller's gold."""
    gold = deepcopy(original_gold)
    gold["cases"]["vertical_dash"] = dict(replay="mixed", deliver_tick=0, cls="code", channel="gameplay",
                                           expect="effect", scope=variant.names["move_player"], effect={"speed": 2})
    return gold


class _VerticalDashVariant:
    def __init__(self, variant):
        self._variant = variant

    def __getattr__(self, name):
        return getattr(self._variant, name)

    def advance(self, player, points, key, speed):
        if speed == 2 and key in ("Left", "Right"):
            speed = 1
        return self._variant.advance(player, points, key, speed)


def grade_variant(variant, case):
    """Adapt only this case's edited movement; speed 1 remains the original replay."""
    return _VerticalDashVariant(variant) if case == "vertical_dash" else variant


def mixed_replay(ticks=65):
    """Exercise both axes repeatedly, including the upper boundary, without pickups.

    The pattern repeats through tick `ticks`, so an edit committed late in a
    long agent trial still sees presses on both axes afterwards.
    """
    keys = ("Up", "Right", "Up", "Left", "Up", "Right", "Up", "Left", "Up", "Right",
            "Down", "Left", "Down", "Right", "Down", "Left", "Down", "Right", "Down", "Left")
    return [[tick, keys[index % len(keys)]] for index, tick in enumerate(range(2, max(ticks, 65) + 1, 2))]
