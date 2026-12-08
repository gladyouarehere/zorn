// Port of Are We Fast Yet's Storage benchmark (MIT, see AWFY-LICENSE.md).
struct Node {
    children: [Option<Handle<Node>>; 4],
    leaf: Option<usize>,
}

struct State {
    checksum: u64,
    seed: u32,
    leaf_slots: usize,
    nodes: Arena<Node>,
    leaves: Seq<Seq<usize>>,
}

cell storage {
    state: State;
    caps: [];
}

fn storage.init() -> State {
    return State {
        checksum: 0,
        seed: 74755,
        leaf_slots: 0,
        nodes: arena_new(),
        leaves: seq_new(),
    };
}

fn build_tree(inout s: State, depth: u32) -> Handle<Node> {
    let node = arena_alloc(inout s.nodes, Node { children: [None; 4], leaf: None });
    if depth == 1 {
        s.seed = (s.seed * 1309 + 13849) & 65535;
        let length = cast<usize>(s.seed % 10 + 1);
        let mut leaf: Seq<usize> = seq_new();
        let leaf_index = seq_len(in s.leaves);
        for i in 0usize..length {
            seq_push(inout leaf, 0);
        }
        seq_push(inout s.leaves, move leaf);
        s.leaf_slots += length;
        s.nodes[node].leaf = Some(leaf_index);
    } else {
        for i in 0usize..4usize {
            let child = build_tree(inout s, depth - 1);
            s.nodes[node].children[i] = Some(child);
        }
    }
    return node;
}

fn storage.step(inout s: State, dt: f64) -> void {
    let root = build_tree(inout s, 7);
    assert arena_contains(in s.nodes, root);
    assert s.seed == 37891;
    assert s.leaf_slots == 22420;
    assert seq_len(in s.leaves) == 4096;
    s.checksum = cast<u64>(arena_len(in s.nodes));
}
