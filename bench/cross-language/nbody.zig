// Port of Are We Fast Yet's NBody kernel (see AWFY-LICENSE.md).
const Body = struct {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,

    fn from(values: [7]f64) Body {
        @setFloatMode(.strict);
        const pi: f64 = 3.141592653589793;
        return .{
            .x = values[0],
            .y = values[1],
            .z = values[2],
            .vx = values[3] * 365.24,
            .vy = values[4] * 365.24,
            .vz = values[5] * 365.24,
            .mass = values[6] * (4.0 * pi * pi),
        };
    }
};

fn initialSystem() [5]Body {
    @setFloatMode(.strict);
    var bodies = [5]Body{
        Body.from(.{ 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0 }),
        Body.from(.{ 4.84143144246472090, -1.16032004402742839, -1.03622044471123109e-1,
            1.66007664274403694e-3, 7.69901118419740425e-3, -6.90460016972063023e-5, 9.54791938424326609e-4 }),
        Body.from(.{ 8.34336671824457987, 4.12479856412430479, -4.03523417114321381e-1,
            -2.76742510726862411e-3, 4.99852801234917238e-3, 2.30417297573763929e-5, 2.85885980666130812e-4 }),
        Body.from(.{ 1.28943695621391310e1, -1.51111514016986312e1, -2.23307578892655734e-1,
            2.96460137564761618e-3, 2.37847173959480950e-3, -2.96589568540237556e-5, 4.36624404335156298e-5 }),
        Body.from(.{ 1.53796971148509165e1, -2.59193146099879641e1, 1.79258772950371181e-1,
            2.68067772490389322e-3, 1.62824170038242295e-3, -9.51592254519715870e-5, 5.15138902046611451e-5 }),
    };
    var px: f64 = 0.0;
    var py: f64 = 0.0;
    var pz: f64 = 0.0;
    for (bodies) |b| {
        px += b.vx * b.mass;
        py += b.vy * b.mass;
        pz += b.vz * b.mass;
    }
    const sun = &bodies[0];
    sun.vx = -(px / sun.mass);
    sun.vy = -(py / sun.mass);
    sun.vz = -(pz / sun.mass);
    return bodies;
}

fn advance(bodies: *[5]Body, dt: f64) void {
    @setFloatMode(.strict);
    for (bodies, 0..) |*a, i| {
        for (bodies[i + 1 ..]) |*b| {
            const dx = a.x - b.x;
            const dy = a.y - b.y;
            const dz = a.z - b.z;
            const squared = dx * dx + dy * dy + dz * dz;
            const magnitude = dt / (squared * @sqrt(squared));
            a.vx -= dx * b.mass * magnitude;
            a.vy -= dy * b.mass * magnitude;
            a.vz -= dz * b.mass * magnitude;
            b.vx += dx * a.mass * magnitude;
            b.vy += dy * a.mass * magnitude;
            b.vz += dz * a.mass * magnitude;
        }
    }
    for (bodies) |*b| {
        b.x += dt * b.vx;
        b.y += dt * b.vy;
        b.z += dt * b.vz;
    }
}

export fn nbody_energy(steps: u32) f64 {
    @setFloatMode(.strict);
    var bodies = initialSystem();
    for (0..steps) |_| {
        advance(&bodies, 0.01);
    }
    var energy: f64 = 0.0;
    for (bodies, 0..) |a, i| {
        energy += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
        for (bodies[i + 1 ..]) |b| {
            const dx = a.x - b.x;
            const dy = a.y - b.y;
            const dz = a.z - b.z;
            energy -= (a.mass * b.mass) / @sqrt(dx * dx + dy * dy + dz * dz);
        }
    }
    return energy;
}
