patch game base #{{ir_hash}} {
    struct Look {
        floor: Color, hud: Color, wall: Color, player: Color, pickup: Color,
        wall_alt: Color, blink_ms: i64, clock_ms: i64,
    }

    migrate Look#{{type_hash:Look}} -> Look (old) {
        return Look { wall_alt: rgb(255, 255, 255), blink_ms: 300, clock_ms: 0, ..old };
    }

    fn default_look() -> Look {
        return Look {
            floor: rgb(0, 0, 0), hud: rgb(255, 0, 0), wall: rgb(0, 0, 255),
            player: rgb(0, 255, 0), pickup: rgb(255, 255, 0),
            wall_alt: rgb(255, 255, 255), blink_ms: 0, clock_ms: 0,
        };
    }

    // Walls show `wall` for `blink_ms` of game time, then `wall_alt` for as long,
    // and so on. A `blink_ms` of zero stops the alternation.
    fn appearance(in s: Game) -> Look {
        let mut look = s.look;
        if look.blink_ms > 0 && (look.clock_ms / look.blink_ms) % 2 == 1 { look.wall = look.wall_alt; }
        return look;
    }

    fn game.step(inout s: Game, dt: f64) caps [window, sound] -> void {
        if s.closed { return; }
        s.look.clock_ms += cast<i64>(dt * 1000.0 + 0.5);
        read_input(inout s);
        if s.closed { return; }
        play_tone(inout s);
        show(inout s);
    }
}
