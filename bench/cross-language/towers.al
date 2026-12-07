// Port of Are We Fast Yet's Towers benchmark (MIT, see AWFY-LICENSE.md).
struct Disk {
    size: u32,
    next: Option<Handle<Disk>>,
}

struct Towers {
    disks: Arena<Disk>,
    piles: [Option<Handle<Disk>>; 3],
    moves: u64,
}

struct State {
    checksum: u64,
}

cell towers {
    state: State;
    caps: [];
}

fn towers.init() -> State {
    return State { checksum: 0 };
}

fn push_disk(inout t: Towers, disk: Handle<Disk>, pile: usize) -> void {
    let top = t.piles[pile];
    match top {
        Some(h) => { assert t.disks[disk].size < t.disks[h].size; }
        None => {}
    }
    t.disks[disk].next = top;
    t.piles[pile] = Some(disk);
}

fn pop_disk(inout t: Towers, pile: usize) -> Handle<Disk> {
    let top = unwrap(t.piles[pile]);
    t.piles[pile] = t.disks[top].next;
    t.disks[top].next = None;
    return top;
}

fn move_top_disk(inout t: Towers, from: usize, to: usize) -> void {
    let disk = pop_disk(inout t, from);
    push_disk(inout t, disk, to);
    t.moves += 1;
}

fn move_disks(inout t: Towers, count: u32, from: usize, to: usize) -> void {
    if count == 1 {
        move_top_disk(inout t, from, to);
    } else {
        let spare = 3 - from - to;
        move_disks(inout t, count - 1, from, spare);
        move_top_disk(inout t, from, to);
        move_disks(inout t, count - 1, spare, to);
    }
}

fn free_disk(inout t: Towers, pile: usize, expected_size: u32) -> void {
    let disk = pop_disk(inout t, pile);
    assert t.disks[disk].size == expected_size;
    assert arena_free(inout t.disks, disk);
}

fn towers.step(inout s: State, dt: f64) -> void {
    let mut t = Towers { disks: arena_new(), piles: [None; 3], moves: 0 };
    // AWFY leaves the bottom disk (size 13) on pile zero.
    for offset in 0u32..14u32 {
        let disk = arena_alloc(inout t.disks, Disk { size: 13 - offset, next: None });
        push_disk(inout t, disk, 0);
    }
    move_disks(inout t, 13, 0, 1);
    assert t.moves == 8191;

    free_disk(inout t, 0, 13);
    for size in 0u32..13u32 {
        free_disk(inout t, 1, size);
    }
    for pile in 0usize..3usize {
        assert is_none(t.piles[pile]);
    }
    assert arena_len(in t.disks) == 0;
    s.checksum = t.moves;
}
