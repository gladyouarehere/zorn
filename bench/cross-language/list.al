// Port of Are We Fast Yet's List benchmark (MIT, see AWFY-LICENSE.md).
struct Node {
    value: u32,
    next: Option<Handle<Node>>,
}

struct State { checksum: u64, }

cell list {
    state: State;
    caps: [];
}

fn list.init() -> State { return State { checksum: 0 }; }

fn make_list(inout nodes: Arena<Node>, length: u32) -> Option<Handle<Node>> {
    if length == 0 { return None; }
    let node = arena_alloc(inout nodes, Node { value: length, next: None });
    let next = make_list(inout nodes, length - 1);
    nodes[node].next = next;
    return Some(node);
}

fn shorter(in nodes: Arena<Node>, x: Option<Handle<Node>>, y: Option<Handle<Node>>) -> bool {
    let mut a = x;
    let mut b = y;
    while is_some(b) {
        if is_none(a) { return true; }
        a = nodes[unwrap(a)].next;
        b = nodes[unwrap(b)].next;
    }
    return false;
}

fn tail(in nodes: Arena<Node>, x: Option<Handle<Node>>, y: Option<Handle<Node>>, z: Option<Handle<Node>>) -> Option<Handle<Node>> {
    if shorter(in nodes, y, x) {
        let a = tail(in nodes, nodes[unwrap(x)].next, y, z);
        let b = tail(in nodes, nodes[unwrap(y)].next, z, x);
        let c = tail(in nodes, nodes[unwrap(z)].next, x, y);
        return tail(in nodes, a, b, c);
    }
    return z;
}

fn length(in nodes: Arena<Node>, list: Option<Handle<Node>>) -> u64 {
    let mut current = list;
    let mut count = 0u64;
    while is_some(current) {
        current = nodes[unwrap(current)].next;
        count += 1;
    }
    return count;
}

fn free_list(inout nodes: Arena<Node>, list: Option<Handle<Node>>) -> void {
    let mut current = list;
    while is_some(current) {
        let node = unwrap(current);
        current = nodes[node].next;
        assert arena_free(inout nodes, node);
    }
}

fn list.step(inout s: State, dt: f64) -> void {
    let mut nodes: Arena<Node> = arena_new();
    let x = make_list(inout nodes, 15);
    let y = make_list(inout nodes, 10);
    let z = make_list(inout nodes, 6);
    let result = tail(in nodes, x, y, z);
    let count = length(in nodes, result);
    assert count == 10;
    free_list(inout nodes, x);
    free_list(inout nodes, y);
    free_list(inout nodes, z);
    assert arena_len(in nodes) == 0;
    s.checksum = count;
}
