struct Entity {
    id: u32,
    x: u32,
    y: u32,
    velocity: u32,
}

struct EventLane {
    current: Option<Handle<Entity>>,
    retired: Option<Handle<Entity>>,
}

struct World {
    entities: Arena<Entity>,
    lanes: [EventLane; 1024],
    size: u32,
    tick: u32,
    accepted: u64,
    rejected: u64,
    checksum: u64,
}

cell ecs {
    state: World;
    caps: [];
}

fn spawn(id: u32) -> Entity {
    return Entity { id: id, x: id * 3, y: id * 5, velocity: 1 + id % 31 };
}

fn ecs.init() -> World {
    return World {
        entities: arena_new(),
        lanes: [EventLane { current: None, retired: None }; 1024],
        size: 0, tick: 0, accepted: 0, rejected: 0, checksum: 0,
    };
}

fn populate(inout s: World, count: u32) -> void {
    assert s.size == 0;
    s.size = count;
    let stride: u32 = count / 1024;
    for id in 0u32..count {
        let h: Handle<Entity> = arena_alloc(inout s.entities, spawn(id));
        if id < stride * 1024 && id % stride == 0 {
            s.lanes[cast<usize>(id / stride)].current = Some(h);
        }
    }
}

fn advance(inout e: Entity) -> void {
    e.x = wrapping_add(e.x, e.velocity);
    e.y = wrapping_add(e.y, e.x);
}

fn mix(hash: u64, value: u64) -> u64 {
    return wrapping_mul(hash ^ value, 1099511628211);
}

fn checksum(in s: World) -> u64 {
    assert arena_len(in s.entities) == cast<usize>(s.size);
    let mut hash: u64 = mix(14695981039346656037, cast<u64>(s.tick));
    hash = mix(hash, s.accepted);
    hash = mix(hash, s.rejected);
    for h in handles(in s.entities) {
        let e: Entity = s.entities[h];
        hash = mix(hash, cast<u64>(e.id));
        hash = mix(hash, cast<u64>(e.x));
        hash = mix(hash, cast<u64>(e.y));
        hash = mix(hash, cast<u64>(e.velocity));
    }
    for i in 0usize..1024usize {
        let h: Handle<Entity> = unwrap(s.lanes[i].current);
        hash = mix(hash, cast<u64>(s.entities[h].id));
    }
    return hash;
}

fn ecs.step(inout s: World, dt: f64) -> void {
    // The harness requests setup and final inspection outside the frame timers.
    if dt > 1.0 {
        populate(inout s, cast<u32>(dt));
        return;
    }
    if dt == 0.0 {
        s.checksum = checksum(in s);
        return;
    }

    let bucket: usize = cast<usize>(s.tick % 4) * 256;
    if s.tick != 0 {
        let previous: usize = (bucket + 768) % 1024;
        for i in previous..previous + 256 {
            let h: Handle<Entity> = unwrap(s.lanes[i].current);
            s.entities[h].velocity += 7;
            s.accepted += 1;
        }
    }

    for i in bucket..bucket + 256 {
        match s.lanes[i].retired {
            Some(stale) => {
                let freed: bool = arena_free(inout s.entities, stale);
                assert !freed;
                s.rejected += 1;
            },
            None => {},
        }
    }
    for i in bucket..bucket + 256 {
        let h: Handle<Entity> = unwrap(s.lanes[i].current);
        let freed: bool = arena_free(inout s.entities, h);
        assert freed;
        s.lanes[i].retired = Some(h);
    }
    for i in 0usize..256usize {
        let id: u32 = s.size + s.tick * 256 + cast<u32>(i);
        s.lanes[bucket + i].current = Some(arena_alloc(inout s.entities, spawn(id)));
    }
    for h in handles(in s.entities) {
        advance(inout s.entities[h]);
    }
    s.tick += 1;
}
