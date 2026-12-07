fn clamp(value: i32) -> i32 {
    if value < 0 {
        return 0;
    }
    return value;
}

fn nudge(inout pos: Vec2, dx: i32) -> void {
    pos.x = clamp(pos.x + dx);
}

fn heal(inout hp: u8) -> void {
    hp += 1u8;
}
