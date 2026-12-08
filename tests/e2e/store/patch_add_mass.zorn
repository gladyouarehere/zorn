patch sim base #{{ir_hash}} {
    struct Particle { position: f32, speed: f32, drag: f32, energy: f32, mass: f32 }

    fn particle(x: f32, v: f32) -> Particle {
        return Particle { position: x, speed: v, drag: 0.5f32, energy: kinetic(v), mass: 1.0f32 };
    }

    // Derived from the element's own position, so each handle's element gets a distinct mass.
    migrate Particle#{{type_hash:Particle}} -> Particle (old) {
        return Particle { mass: old.position + 1.0f32, ..old };
    }
}
