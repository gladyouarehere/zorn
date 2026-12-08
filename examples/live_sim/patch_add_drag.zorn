patch sim base #{{ir_hash}} {
    struct Particle { position: f32, speed: f32, drag: f32, energy: f32 }

    fn kinetic(v: f32) -> f32 { return 0.5f32 * v * v; }

    fn particle(x: f32, v: f32) -> Particle {
        return Particle { position: x, speed: v, drag: 0.5f32, energy: kinetic(v) };
    }

    migrate Particle#{{type_hash:Particle}} -> Particle (old) {
        return Particle { drag: 0.5f32, energy: kinetic(old.speed), ..old };
    }

    fn sim.step(inout w: World, dt: f64) -> void {
        for h in handles(in w.particles) {
            let speed = w.particles[h].speed * (1.0f32 - w.particles[h].drag);
            w.particles[h].speed = speed;
            w.particles[h].position += speed;
            w.particles[h].energy = kinetic(speed);
        }
    }
}
