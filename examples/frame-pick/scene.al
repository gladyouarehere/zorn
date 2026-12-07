struct Piece {
    tint: u8,
}

struct Scene {
    left: Piece,
    right: Piece,
}

cell frame_pick {
    state: Scene;
}

fn frame_pick.init() -> Scene {
    return Scene { left: Piece { tint: 1 }, right: Piece { tint: 2 } };
}

fn frame_pick.step(inout _scene: Scene, _dt: f64) -> void {}
