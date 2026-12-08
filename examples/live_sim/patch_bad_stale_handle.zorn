patch sim base #{{ir_hash}} {
    fn sim.step(inout w: World, dt: f64) -> void {
        let leader = w.leader;
        assert arena_free(inout w.particles, leader);
        w.particles[leader].position = 0.0f32;
    }
}
