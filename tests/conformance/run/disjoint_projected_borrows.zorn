//! ticks: 1
//! expect-state: {"left":[70,20],"right":[30,12],"arena_first":52,"arena_second":8}

struct Point {
    x: i32,
}

struct Particle {
    pos: Point,
}

fn alter(inout left: i32, inout right: i32, copied: i32) -> void {
    let before = left;
    left = right + copied * 5;
    right = before - copied + 8;
}

struct State {
    left: [i32; 2],
    right: [i32; 2],
    first: Arena<Particle>,
    second: Arena<Particle>,
    arena_first: i32,
    arena_second: i32,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        left: [10, 20], right: [30, 40], first: arena_new(), second: arena_new(), arena_first: 0, arena_second: 0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    alter(inout s.left[0], inout s.right[1], 6);
    let a = arena_alloc(inout s.first, Particle { pos: Point { x: 8 } });
    let b = arena_alloc(inout s.second, Particle { pos: Point { x: 12 } });
    alter(inout s.first[a].pos.x, inout s.second[b].pos.x, s.first[a].pos.x);
    s.arena_first = s.first[a].pos.x;
    s.arena_second = s.second[b].pos.x;
}
