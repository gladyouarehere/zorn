patch sim base #{{ir_hash}} {
    struct Particle { position: f32, speed: f32, mass: f32 }

    migrate Particle#{{type_hash:Particle}} -> Particle (old) {
        return Particle { mass: 1.0f32, ..old };
    }
}
