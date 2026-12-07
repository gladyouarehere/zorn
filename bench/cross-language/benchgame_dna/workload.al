// Benchmarks Game tree allocation and DNA kernels. The host supplies immutable
// reference tables and, for reverse complement, the FASTA input before the step.
struct Node { left: Option<Handle<Node>>, right: Option<Handle<Node>> }
struct State {
    size: u32,
    operation: u32,
    tables: Bytes,
    input: Bytes,
    output: Bytes,
    retained: Arena<Node>,
    root: Option<Handle<Node>>,
    checksum: u64,
}
cell dna { state: State; caps: []; }
fn dna.init() -> State {
    return State { size: 0, operation: 0, tables: bytes_new(), input: bytes_new(), output: bytes_new(), retained: arena_new(), root: None, checksum: 0 };
}

fn make_tree(inout arena: Arena<Node>, depth: u32) -> Handle<Node> {
    if depth == 0 { return arena_alloc(inout arena, Node { left: None, right: None }); }
    let left = make_tree(inout arena, depth - 1);
    let right = make_tree(inout arena, depth - 1);
    return arena_alloc(inout arena, Node { left: Some(left), right: Some(right) });
}
fn check_tree(in arena: Arena<Node>, root: Handle<Node>) -> u64 {
    if is_none(arena[root].left) {
        assert is_none(arena[root].right);
        return 1;
    }
    let left = check_tree(in arena, unwrap(arena[root].left));
    let right = check_tree(in arena, unwrap(arena[root].right));
    return 1 + left + right;
}
fn expected_nodes(depth: u32) -> u64 {
    let mut result = 1u64;
    let mut i = 0u32;
    while i < depth { result = result * 2 + 1; i += 1; }
    return result;
}

fn header(inout s: State, start: usize, len: usize) -> void {
    for i in 0usize..len {
        let b = bytes_get(in s.tables, start + i);
        bytes_push(inout s.output, b);
    }
}
fn generate(inout s: State) -> void {
    let count = cast<usize>(s.size);
    let n = count / 10;
    let mut seed = 42u32;
    let iub_probs: [f64; 15] = [0.27, 0.12, 0.12, 0.27, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02];
    let iub_bases: [u8; 15] = [97, 99, 103, 116, 66, 68, 72, 75, 77, 78, 82, 83, 86, 87, 89];
    let homo_probs: [f64; 4] = [0.3029549426680, 0.1979883004921, 0.1975473066391, 0.3015094502008];
    let homo_bases: [u8; 4] = [97, 99, 103, 116];
    let mut iub: [f64; 15] = [0.0; 15];
    let mut homo: [f64; 4] = [0.0; 4];
    let mut probability = 0.0f64;
    for i in 0usize..15usize { probability += iub_probs[i]; iub[i] = probability; }
    probability = 0.0;
    for i in 0usize..4usize { probability += homo_probs[i]; homo[i] = probability; }
    for record in 0usize..3usize {
        let mut length = 2 * n;
        if record == 0 { header(inout s, 543, 22); }
        if record == 1 { length = 3 * n; header(inout s, 565, 25); }
        if record == 2 { length = count - 5 * n; header(inout s, 590, 30); }
        for i in 0usize..length {
            let mut b = 0u8;
            if record == 0 {
                b = bytes_get(in s.tables, i % 287);
            } else {
                seed = (seed * 3877 + 29573) % 139968;
                let random = cast<f64>(seed) / 139968.0;
                let mut index = 0usize;
                if record == 1 {
                    while index < 14 && random >= iub[index] { index += 1; }
                    b = iub_bases[index];
                } else {
                    while index < 3 && random >= homo[index] { index += 1; }
                    b = homo_bases[index];
                }
            }
            bytes_push(inout s.output, b);
            if i % 60 == 59 { bytes_push(inout s.output, 10); }
        }
        if length % 60 != 0 { bytes_push(inout s.output, 10); }
    }
}
fn reverse(inout s: State) -> void {
    let n = bytes_len(in s.input);
    let mut position = 0usize;
    while position < n {
        assert bytes_get(in s.input, position) == 62;
        while position < n {
            let c = bytes_get(in s.input, position);
            bytes_push(inout s.output, c);
            position += 1;
            if c == 10 { break; }
        }
        let start = position;
        while position < n && bytes_get(in s.input, position) != 62 { position += 1; }
        let mut cursor = position;
        let mut line = 0usize;
        while cursor > start {
            cursor -= 1;
            let c = bytes_get(in s.input, cursor);
            if c != 10 && c != 13 {
                let other = bytes_get(in s.tables, 287 + cast<usize>(c));
                assert other != 0;
                bytes_push(inout s.output, other);
                line += 1;
                if line == 60 { bytes_push(inout s.output, 10); line = 0; }
            }
        }
        if line != 0 { bytes_push(inout s.output, 10); }
    }
}
fn dna.step(inout s: State, dt: f64) -> void {
    if s.operation == 0 {
        let mut nodes: Arena<Node> = arena_new();
        let root = make_tree(inout nodes, s.size);
        let result = check_tree(in nodes, root);
        let expected = expected_nodes(s.size);
        assert result == expected;
        assert arena_len(in nodes) == cast<usize>(expected);
        s.checksum = result;
    } else if s.operation == 1 {
        generate(inout s);
    } else if s.operation == 2 {
        reverse(inout s);
    } else if s.operation == 3 {
        let root = make_tree(inout s.retained, s.size);
        s.root = Some(root);
        s.checksum = check_tree(in s.retained, root);
        assert s.checksum == expected_nodes(s.size);
        assert arena_len(in s.retained) == cast<usize>(s.checksum);
    } else {
        s.checksum = check_tree(in s.retained, unwrap(s.root));
        assert s.checksum == expected_nodes(s.size);
    }
}
