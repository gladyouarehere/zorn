// Port of Are We Fast Yet's NBody kernel (see AWFY-LICENSE.md).
use std::f64::consts::PI;

#[derive(Clone, Copy)]
struct Body {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,
}

fn body([x, y, z, vx, vy, vz, mass]: [f64; 7]) -> Body {
    Body {
        x,
        y,
        z,
        vx: vx * 365.24,
        vy: vy * 365.24,
        vz: vz * 365.24,
        mass: mass * (4.0 * PI * PI),
    }
}

fn initial_system() -> [Body; 5] {
    let mut bodies = [
        body([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        body([
            4.84143144246472090,
            -1.16032004402742839,
            -1.03622044471123109e-1,
            1.66007664274403694e-3,
            7.69901118419740425e-3,
            -6.90460016972063023e-5,
            9.54791938424326609e-4,
        ]),
        body([
            8.34336671824457987,
            4.12479856412430479,
            -4.03523417114321381e-1,
            -2.76742510726862411e-3,
            4.99852801234917238e-3,
            2.30417297573763929e-5,
            2.85885980666130812e-4,
        ]),
        body([
            1.28943695621391310e1,
            -1.51111514016986312e1,
            -2.23307578892655734e-1,
            2.96460137564761618e-3,
            2.37847173959480950e-3,
            -2.96589568540237556e-5,
            4.36624404335156298e-5,
        ]),
        body([
            1.53796971148509165e1,
            -2.59193146099879641e1,
            1.79258772950371181e-1,
            2.68067772490389322e-3,
            1.62824170038242295e-3,
            -9.51592254519715870e-5,
            5.15138902046611451e-5,
        ]),
    ];
    let (mut px, mut py, mut pz) = (0.0, 0.0, 0.0);
    for b in &bodies {
        px += b.vx * b.mass;
        py += b.vy * b.mass;
        pz += b.vz * b.mass;
    }
    let sun = &mut bodies[0];
    sun.vx = -(px / sun.mass);
    sun.vy = -(py / sun.mass);
    sun.vz = -(pz / sun.mass);
    bodies
}

fn advance(bodies: &mut [Body; 5], dt: f64) {
    for i in 0..bodies.len() {
        let (left, right) = bodies.split_at_mut(i + 1);
        let a = &mut left[i];
        for b in right {
            let dx = a.x - b.x;
            let dy = a.y - b.y;
            let dz = a.z - b.z;
            let squared = dx * dx + dy * dy + dz * dz;
            let magnitude = dt / (squared * squared.sqrt());
            a.vx -= dx * b.mass * magnitude;
            a.vy -= dy * b.mass * magnitude;
            a.vz -= dz * b.mass * magnitude;
            b.vx += dx * a.mass * magnitude;
            b.vy += dy * a.mass * magnitude;
            b.vz += dz * a.mass * magnitude;
        }
    }
    for b in bodies {
        b.x += dt * b.vx;
        b.y += dt * b.vy;
        b.z += dt * b.vz;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nbody_energy(steps: u32) -> f64 {
    let mut bodies = initial_system();
    for _ in 0..steps {
        advance(&mut bodies, 0.01);
    }
    let mut energy = 0.0;
    for (i, a) in bodies.iter().enumerate() {
        energy += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
        for b in &bodies[i + 1..] {
            let dx = a.x - b.x;
            let dy = a.y - b.y;
            let dz = a.z - b.z;
            energy -= (a.mass * b.mass) / (dx * dx + dy * dy + dz * dz).sqrt();
        }
    }
    energy
}
