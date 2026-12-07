// Port of Are We Fast Yet's NBody kernel (see AWFY-LICENSE.md).
extern "C" fn al_sqrt_f64(x: f64) -> f64;

struct Body {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,
}

struct NBodyState {
    size: u32,
    checksum: f64,
}

cell nbody {
    state: NBodyState;
    caps: [];
}

fn body(x: f64, y: f64, z: f64, vx: f64, vy: f64, vz: f64, mass: f64) -> Body {
    let pi: f64 = 3.141592653589793;
    return Body {
        x: x, y: y, z: z,
        vx: vx * 365.24, vy: vy * 365.24, vz: vz * 365.24,
        mass: mass * (4.0 * pi * pi),
    };
}

fn initial_system() -> [Body; 5] {
    let mut bodies: [Body; 5] = [
        body(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0),
        body(4.84143144246472090, -1.16032004402742839, -1.03622044471123109e-1,
            1.66007664274403694e-3, 7.69901118419740425e-3, -6.90460016972063023e-5, 9.54791938424326609e-4),
        body(8.34336671824457987, 4.12479856412430479, -4.03523417114321381e-1,
            -2.76742510726862411e-3, 4.99852801234917238e-3, 2.30417297573763929e-5, 2.85885980666130812e-4),
        body(1.28943695621391310e1, -1.51111514016986312e1, -2.23307578892655734e-1,
            2.96460137564761618e-3, 2.37847173959480950e-3, -2.96589568540237556e-5, 4.36624404335156298e-5),
        body(1.53796971148509165e1, -2.59193146099879641e1, 1.79258772950371181e-1,
            2.68067772490389322e-3, 1.62824170038242295e-3, -9.51592254519715870e-5, 5.15138902046611451e-5),
    ];
    let mut px: f64 = 0.0;
    let mut py: f64 = 0.0;
    let mut pz: f64 = 0.0;
    for i in 0usize..5usize {
        let b = bodies[i];
        px += b.vx * b.mass;
        py += b.vy * b.mass;
        pz += b.vz * b.mass;
    }
    let solar_mass = bodies[0].mass;
    bodies[0].vx = -(px / solar_mass);
    bodies[0].vy = -(py / solar_mass);
    bodies[0].vz = -(pz / solar_mass);
    return bodies;
}

fn advance(inout bodies: [Body; 5], dt: f64) -> void {
    // Update velocities for each unordered pair before drifting positions.
    for i in 0usize..5usize {
        let mut a = bodies[i];
        for j in (i + 1)..5usize {
            let mut b = bodies[j];
            let dx = a.x - b.x;
            let dy = a.y - b.y;
            let dz = a.z - b.z;
            let squared = dx * dx + dy * dy + dz * dz;
            let magnitude = dt / (squared * al_sqrt_f64(squared));
            a.vx -= dx * b.mass * magnitude;
            a.vy -= dy * b.mass * magnitude;
            a.vz -= dz * b.mass * magnitude;
            b.vx += dx * a.mass * magnitude;
            b.vy += dy * a.mass * magnitude;
            b.vz += dz * a.mass * magnitude;
            bodies[j] = b;
        }
        bodies[i] = a;
    }
    for i in 0usize..5usize {
        let mut b = bodies[i];
        b.x += dt * b.vx;
        b.y += dt * b.vy;
        b.z += dt * b.vz;
        bodies[i] = b;
    }
}

fn energy(in bodies: [Body; 5]) -> f64 {
    let mut result: f64 = 0.0;
    for i in 0usize..5usize {
        let a = bodies[i];
        result += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
        for j in (i + 1)..5usize {
            let b = bodies[j];
            let dx = a.x - b.x;
            let dy = a.y - b.y;
            let dz = a.z - b.z;
            result -= (a.mass * b.mass) / al_sqrt_f64(dx * dx + dy * dy + dz * dz);
        }
    }
    return result;
}

fn nbody.init() -> NBodyState {
    return NBodyState { size: 250000, checksum: 0.0 };
}

fn nbody.step(inout s: NBodyState, _dt: f64) -> void {
    let mut bodies = initial_system();
    for _i in 0u32..s.size {
        advance(inout bodies, 0.01);
    }
    s.checksum = energy(in bodies);
}
