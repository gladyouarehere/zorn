/// A position on the grid.
struct Vec2 {
    x: i32,
    y: i32,
}

struct Player {
    pos: Vec2,
    hp: u8,
}

struct Enemy {
    pos: Vec2,
    health: u8,
}

struct World {
    player: Player,
    enemy: Enemy,
    ticks: u64,
}

cell world {
    state: World;
}

fn nudge(inout pos: Vec2, dx: i32) -> void {
    pos.x = clamp(pos.x + dx);
}

fn heal(inout hp: u8) -> void {
    hp += 1u8;
}

fn world.init() -> World {
    return World {
        player: Player { pos: Vec2 { x: 0, y: 0 }, hp: 3u8 },
        enemy: Enemy { pos: Vec2 { x: 5, y: 5 }, health: 2u8 },
        ticks: 0u64,
    };
}

fn world.step(inout w: World, _dt: f64) -> void {
    w.ticks += 1u64;
    nudge(inout w.player.pos, 1);
    nudge(inout w.enemy.pos, -1);
    heal(inout w.player.hp);
    heal(inout w.enemy.health);
    w.enemy.pos.y = clamp(w.enemy.pos.y);
}

fn clamp(value: i32) -> i32 {
    if value < 0 {
        return 0;
    }
    return value;
}
