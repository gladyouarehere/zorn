struct Player {
    fill: u8,
}

struct Decal {
    fill: u8,
}

cell game {
    state: Player;
}

fn shade(value: u8) -> u8 {
    // 🎨
    return value;
}

fn draw(in player: Player) -> u8 {
    return shade(player.fill);
}

fn touch(inout _value: u8) -> void {}

fn game.init() -> Player {
    return Player { fill: 7u8 };
}

fn game.step(inout player: Player, _dt: f64) -> void {
    player.fill = draw(in player);
    touch(inout player.fill);
}
