// A table of 4 KiB values. The host gives each invocation its own domain.
struct Block {
    data: [u8; 4096],
}

struct State {
    size: u32,
    checksum: u64,
    blocks: Arena<Block>,
}

cell memory {
    state: State;
    caps: [];
}

fn memory.init() -> State {
    return State { size: 0, checksum: 0, blocks: arena_new() };
}

fn memory.step(inout s: State, dt: f64) -> void {
    if arena_len(in s.blocks) == 0 {
        let mut block = Block { data: [0; 4096] };
        block.data[0] = 1;
        block.data[4095] = 2;
        for i in 0u32..s.size {
            let h = arena_alloc(inout s.blocks, block);
            assert arena_contains(in s.blocks, h);
        }
    }
    let mut sum = 0u64;
    for h in handles(in s.blocks) {
        sum += cast<u64>(s.blocks[h].data[0]);
        sum += cast<u64>(s.blocks[h].data[4095]);
    }
    assert arena_len(in s.blocks) == cast<usize>(s.size);
    s.checksum = sum;
}
