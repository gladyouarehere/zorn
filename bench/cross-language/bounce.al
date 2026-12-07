// Port of Are We Fast Yet's Bounce benchmark (MIT, see AWFY-LICENSE.md).
struct Ball {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
}

struct State {
    checksum: u64,
    ball_count: usize,
}

cell bounce {
    state: State;
    caps: [];
    invariant: state.ball_count == 100;
}

fn bounce.init() -> State {
    return State { checksum: 0, ball_count: 100 };
}

fn next_random(inout seed: i32) -> i32 {
    seed = seed * 1309 + 13849 & 65535;
    return seed;
}

fn abs_velocity(v: i32) -> i32 {
    if v < 0 {
        return 0 - v;
    }
    return v;
}

fn advance(inout b: Ball) -> bool {
    b.x += b.vx;
    b.y += b.vy;
    let mut bounced = false;
    if b.x > 500 {
        b.x = 500;
        b.vx = 0 - abs_velocity(b.vx);
        bounced = true;
    }
    if b.x < 0 {
        b.x = 0;
        b.vx = abs_velocity(b.vx);
        bounced = true;
    }
    if b.y > 500 {
        b.y = 500;
        b.vy = 0 - abs_velocity(b.vy);
        bounced = true;
    }
    if b.y < 0 {
        b.y = 0;
        b.vy = abs_velocity(b.vy);
        bounced = true;
    }
    return bounced;
}

fn bounce.step(inout s: State, _dt: f64) -> void {
    let mut seed: i32 = 74755;
    let mut balls = [Ball { x: 0, y: 0, vx: 0, vy: 0 }; 100];
    // Keep dynamic index checks in the generated benchmark.
    let ball_count = s.ball_count;
    for i in 0usize..ball_count {
        let x = next_random(inout seed) % 500;
        let y = next_random(inout seed) % 500;
        let vx = next_random(inout seed) % 300 - 150;
        let vy = next_random(inout seed) % 300 - 150;
        balls[i] = Ball { x: x, y: y, vx: vx, vy: vy };
    }
    let mut bounces: i32 = 0;
    for _tick in 0usize..50 {
        for i in 0usize..ball_count {
            if advance(inout balls[i]) {
                bounces += 1;
            }
        }
    }
    s.checksum = cast<u64>(bounces);
}
