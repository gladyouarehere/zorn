/// Steady-state workload `particles`: iteration over an `Arena` with f64 math and handle
/// lookups. Every particle is pulled towards a partner particle (a handle stored in the
/// element, so each update makes three generation-checked arena accesses), falls under
/// gravity, is damped, and bounces inside a 100x100 box. `step` runs 24 sub-steps over 4096
/// particles. The state evolves; the validated result is the checksum after exactly 3 steps.
struct P {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    partner: Option<Handle<P>>,
}

struct S {
    ps: Arena<P>,
    substeps: u64,
    checksum: f64,
    steps: u64,
}

cell particles {
    state: S;
    caps: [];
}

fn particles.init() -> S {
    let mut ps: Arena<P> = arena_new();
    let mut hs: [Option<Handle<P>>; 4096] = [None; 4096];
    for i in 0usize..4096usize {
        let x: f64 = cast<f64>(i % 97) + 0.5;
        let y: f64 = cast<f64>(i % 89) + 0.25;
        hs[i] = Some(arena_alloc(inout ps, P { x: x, y: y, vx: 0.0, vy: 0.0, partner: None }));
    }
    for i in 0usize..4096usize {
        let me: Handle<P> = unwrap(hs[i]);
        ps[me].partner = hs[(i * 17 + 5) % 4096];
    }
    return S { ps: move ps, substeps: 24, checksum: 0.0, steps: 0 };
}

fn particles.step(inout s: S, _dt: f64) -> void {
    let k: f64 = 1e-3;
    let mut sum: f64 = 0.0;
    for _sub in 0u64..s.substeps {
        sum = 0.0;
        for h in handles(in s.ps) {
            match s.ps[h].partner {
                Some(q) => {
                    let ax: f64 = (s.ps[q].x - s.ps[h].x) * 0.5;
                    let ay: f64 = (s.ps[q].y - s.ps[h].y) * 0.5 - 9.81;
                    s.ps[h].vx = (s.ps[h].vx + ax * k) * 0.999;
                    s.ps[h].vy = (s.ps[h].vy + ay * k) * 0.999;
                },
                None => {},
            }
            s.ps[h].x += s.ps[h].vx * k;
            s.ps[h].y += s.ps[h].vy * k;
            if s.ps[h].x < 0.0 {
                s.ps[h].x = -s.ps[h].x;
                s.ps[h].vx = -s.ps[h].vx;
            }
            if s.ps[h].x > 1e2 {
                s.ps[h].x = 2e2 - s.ps[h].x;
                s.ps[h].vx = -s.ps[h].vx;
            }
            if s.ps[h].y < 0.0 {
                s.ps[h].y = -s.ps[h].y;
                s.ps[h].vy = -s.ps[h].vy;
            }
            if s.ps[h].y > 1e2 {
                s.ps[h].y = 2e2 - s.ps[h].y;
                s.ps[h].vy = -s.ps[h].vy;
            }
            sum = sum + s.ps[h].x + s.ps[h].y;
        }
    }
    s.checksum = sum;
    s.steps = s.steps + 1;
}
