patch game base #{{ir_hash}} {
    struct Player { x: i64, y: i64, collisions: u32 }

    migrate Player#{{type_hash:Player}} -> Player (old) {
        return Player { collisions: 0, ..old };
    }

    fn player_start() -> Player { return Player { x: 2, y: 6, collisions: 0 }; }

    fn move_player(inout s: Game, dx: i64, dy: i64) -> void {
        for _i in 0i64..movement_speed() {
            if s.score >= 14 { return; }
            let x = s.player.x + dx;
            let y = s.player.y + dy;
            if blocked(x, y) { s.player.collisions += 1; return; }
            s.player.x = x;
            s.player.y = y;
            s.dirty = true;
            if x == target_x(s.score) && y == 6 {
                s.score += 1;
                s.tone_chunks = 4;
            }
        }
    }
}
