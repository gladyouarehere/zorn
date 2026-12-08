patch sim base #{{ir_hash}} {
    fn set_position(inout p: Particle, in target: Particle) -> void {
        p.position = target.position;
    }

    fn sim.step(inout w: World, dt: f64) -> void {
        set_position(inout w.particles[w.leader], in w.particles[w.leader]);
    }
}
