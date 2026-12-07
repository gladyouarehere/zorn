use std::time::Instant;

const WIDTH: usize = 256;
const LANES: usize = 4 * WIDTH;

#[derive(Clone, Copy, Default)]
struct Handle {
    index: u32,
    generation: u32,
}

struct Entity {
    id: u32,
    x: u32,
    y: u32,
    velocity: u32,
}

impl Entity {
    fn new(id: u32) -> Self {
        Self {
            id,
            x: id * 3,
            y: id * 5,
            velocity: 1 + id % 31,
        }
    }
}

struct Arena {
    slots: Vec<Entity>,
    generations: Vec<u32>,
    free_head: u32,
}

impl Arena {
    fn new(size: usize) -> Self {
        Self {
            slots: Vec::with_capacity(size),
            generations: Vec::with_capacity(size),
            free_head: u32::MAX,
        }
    }

    fn live(&self, h: Handle) -> bool {
        h.generation & 1 != 0 && self.generations.get(h.index as usize) == Some(&h.generation)
    }

    fn at(&mut self, h: Handle) -> &mut Entity {
        assert!(self.live(h));
        &mut self.slots[h.index as usize]
    }

    fn release(&mut self, h: Handle) -> bool {
        if !self.live(h) {
            return false;
        }
        let i = h.index as usize;
        self.generations[i] += 1;
        if self.generations[i] != u32::MAX - 1 {
            self.slots[i].id = self.free_head;
            self.free_head = h.index;
        }
        true
    }

    fn allocate(&mut self, e: Entity) -> Handle {
        let index = self.free_head;
        if index == u32::MAX {
            let index = self.slots.len() as u32;
            self.slots.push(e);
            self.generations.push(1);
            return Handle {
                index,
                generation: 1,
            };
        }
        let i = index as usize;
        self.free_head = self.slots[i].id;
        self.slots[i] = e;
        self.generations[i] += 1;
        Handle {
            index,
            generation: self.generations[i],
        }
    }

    fn sweep(&mut self, mut visit: impl FnMut(&mut Entity)) {
        for i in 0..self.slots.len() {
            let generation = self.generations[i];
            if generation & 1 != 0 {
                visit(self.at(Handle {
                    index: i as u32,
                    generation,
                }));
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Lane {
    current: Handle,
    retired: Handle,
}

struct World {
    arena: Arena,
    lanes: [Lane; LANES],
    size: usize,
    tick: usize,
    accepted: u64,
    rejected: u64,
}

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(1099511628211)
}

impl World {
    fn new(size: usize) -> Self {
        let mut world = Self {
            arena: Arena::new(size),
            lanes: [Lane::default(); LANES],
            size,
            tick: 0,
            accepted: 0,
            rejected: 0,
        };
        let stride = size / LANES;
        for i in 0..size {
            let h = world.arena.allocate(Entity::new(i as u32));
            if i < stride * LANES && i % stride == 0 {
                world.lanes[i / stride].current = h;
            }
        }
        world
    }

    fn step(&mut self) {
        let bucket = self.tick % 4 * WIDTH;
        if self.tick != 0 {
            let previous = (bucket + 3 * WIDTH) % LANES;
            for lane in &self.lanes[previous..previous + WIDTH] {
                self.arena.at(lane.current).velocity += 7;
                self.accepted += 1;
            }
        }
        let due = &mut self.lanes[bucket..bucket + WIDTH];
        for lane in due.iter() {
            if lane.retired.generation != 0 {
                assert!(!self.arena.release(lane.retired));
                self.rejected += 1;
            }
        }
        for lane in due.iter_mut() {
            assert!(self.arena.release(lane.current));
            lane.retired = lane.current;
        }
        for (i, lane) in due.iter_mut().enumerate() {
            let id = (self.size + self.tick * WIDTH + i) as u32;
            lane.current = self.arena.allocate(Entity::new(id));
        }
        self.arena.sweep(|e| {
            e.x = e.x.wrapping_add(e.velocity);
            e.y = e.y.wrapping_add(e.x);
        });
        self.tick += 1;
    }

    fn checksum(&mut self) -> u64 {
        let mut hash = mix(
            mix(mix(14695981039346656037, self.tick as u64), self.accepted),
            self.rejected,
        );
        let mut count = 0;
        self.arena.sweep(|e| {
            for word in [e.id, e.x, e.y, e.velocity] {
                hash = mix(hash, u64::from(word));
            }
            count += 1;
        });
        assert_eq!(count, self.size);
        for lane in self.lanes {
            hash = mix(hash, u64::from(self.arena.at(lane.current).id));
        }
        hash
    }
}

fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let [size, warmup, ticks] = args[..] else {
        panic!("expected ENTITIES WARMUP TICKS")
    };
    let mut world = World::new(size);
    let mut frames = vec![0; ticks];
    for _ in 0..warmup {
        world.step();
    }
    for frame in &mut frames {
        let start = Instant::now();
        world.step();
        *frame = start.elapsed().as_nanos();
    }
    println!("{:016x}", world.checksum());
    for frame in frames {
        println!("{frame}");
    }
}
