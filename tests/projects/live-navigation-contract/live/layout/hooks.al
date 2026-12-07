fn world.init() -> World {
    return World {
        player: Player { pos: Vec2 { x: 0, y: 0 }, hp: 3u8 },
        enemy: Enemy { pos: Vec2 { x: 5, y: 5 }, hp: 2u8 },
        ticks: 0u64,
    };
}

fn world.step(inout w: World, _dt: f64) -> void {
    w.ticks += 1u64;
    nudge(inout w.player.pos, 1);
    nudge(inout w.enemy.pos, -1);
    heal(inout w.player.hp);
    heal(inout w.enemy.hp);
    w.enemy.pos.y = clamp(w.enemy.pos.y);
}
