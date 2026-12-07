// CD aircraft collision detector, derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// A simulator moves pairs of aircraft for 200 frames; the detector keeps their positions in a
// red-black tree, draws every motion on a 2D voxel grid kept in another red-black tree, and
// tests the motions that share a voxel for 4D intersection. Tree nodes are arena slots linked
// by generational handles. Agentlang has no generic functions, so the tree is written once per
// key type, as the C++ version instantiates its template.
extern "C" fn al_sqrt_f64(x: f64) -> f64;

struct Vector2D { x: f64, y: f64 }
struct Vector3D { x: f64, y: f64, z: f64 }
struct CallSign { value: i32 }
struct Aircraft { callsign: CallSign, position: Vector3D }
struct Motion { callsign: CallSign, pos_one: Vector3D, pos_two: Vector3D }
struct Collision { aircraft_a: CallSign, aircraft_b: CallSign, position: Vector3D }

enum Color { Red, Black }

// RedBlackTree<CallSign, Vector3D>. AWFY's per-frame seen map stores `true` for every key;
// presence is all it records, so it reuses this tree and ignores the stored value.
struct CallNode {
    key: CallSign,
    value: Vector3D,
    left: Option<Handle<CallNode>>,
    right: Option<Handle<CallNode>>,
    parent: Option<Handle<CallNode>>,
    color: Color,
}
struct CallTree { nodes: Arena<CallNode>, root: Option<Handle<CallNode>> }
struct CallInsert { is_new_entry: bool, new_node: Option<Handle<CallNode>>, old_value: Vector3D }

// RedBlackTree<Vector2D, Vector<Motion>*>: the value indexes the frame's motion lists. The
// per-motion seen map reuses this tree in the same way as the call-sign tree.
struct VoxelNode {
    key: Vector2D,
    value: usize,
    left: Option<Handle<VoxelNode>>,
    right: Option<Handle<VoxelNode>>,
    parent: Option<Handle<VoxelNode>>,
    color: Color,
}
struct VoxelTree { nodes: Arena<VoxelNode>, root: Option<Handle<VoxelNode>> }
struct VoxelInsert { is_new_entry: bool, new_node: Option<Handle<VoxelNode>>, old_value: usize }

struct CollisionDetector { state: CallTree }
struct Simulator { aircraft: Seq<CallSign> }

struct Reduction { n: i32, y0: f64, y1: f64 }
struct HighWord { word: u32, scale: f64 }

struct State { checksum: u64, size: u32 }

cell cd { state: State; caps: []; }
fn cd.init() -> State { return State { checksum: 0, size: 100 }; }

// Sine and cosine: the platform has no trigonometric import, so these follow fdlibm 5.3
// (s_sin.c, s_cos.c, k_sin.c, k_cos.c and the medium-size case of e_rem_pio2.c) operation for
// operation. Agentlang cannot reinterpret float bits; each test of an IEEE-754 high word
// compares |x| with the exact double at that word's boundary instead. Arguments must satisfy
// |x| < 1647100 (high word 0x413921fb); larger ones would need __kernel_rem_pio2.
//
// fdlibm: Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
// Developed at SunSoft, a Sun Microsystems, Inc. business.
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.
fn kernel_sin(x: f64, y: f64, iy: i32) -> f64 {
    let mut ax = x;
    if ax < 0.0 { ax = -ax; }
    // |x| < 2^-27 (high word 0x3e400000).
    if ax < 7.450580596923828e-9 { return x; }
    let z = x * x;
    let v = z * x;
    // S2..S6; S1 = -0.16666666666666632.
    let r = 0.00833333333332249 + z * (-0.0001984126982985795 + z * (2.7557313707070068e-6
        + z * (-2.5050760253406863e-8 + z * 1.58969099521155e-10)));
    if iy == 0 { return x + v * (-0.16666666666666632 + z * r); }
    return x - ((z * (0.5 * y - v * r) - y) - v * -0.16666666666666632);
}

fn kernel_cos(x: f64, y: f64) -> f64 {
    let mut ax = x;
    if ax < 0.0 { ax = -ax; }
    if ax < 7.450580596923828e-9 { return 1.0; }
    let z = x * x;
    // C1..C6.
    let r = z * (0.0416666666666666 + z * (-0.001388888888887411 + z * (2.480158728947673e-5
        + z * (-2.7557314351390663e-7 + z * (2.087572321298175e-9 + z * -1.1359647557788195e-11)))));
    // |x| < 0.3 (high word below 0x3fd33333).
    if ax < 0.2999999523162842 { return 1.0 - (0.5 * z - (z * r - x * y)); }
    let mut qx = 0.28125;
    // Unless |x| > 0.78125 (high word above 0x3fe90000), qx is |x| with its low word cleared,
    // divided by four: fdlibm's INSERT_WORDS(qx, ix - 0x00200000, 0).
    if ax < 0.7812504768371582 {
        let mut unit = 2097152.0;
        if ax < 0.5 { unit = 4194304.0; }
        qx = cast<f64>(cast<u64>(ax * unit)) / unit / 4.0;
    }
    let hz = 0.5 * z - qx;
    let a = 1.0 - qx;
    return a - (hz - (z * r - x * y));
}

// The high word (fdlibm's __HI) of a double in [1, 2^21) and the power of two 2^e of its binade.
fn high_word(v: f64) -> HighWord {
    let mut scale = 1.0;
    let mut exponent: u32 = 1023;
    if v >= scale * 65536.0 { scale = scale * 65536.0; exponent += 16; }
    if v >= scale * 256.0 { scale = scale * 256.0; exponent += 8; }
    if v >= scale * 16.0 { scale = scale * 16.0; exponent += 4; }
    if v >= scale * 4.0 { scale = scale * 4.0; exponent += 2; }
    if v >= scale * 2.0 { scale = scale * 2.0; exponent += 1; }
    let fraction = cast<u32>((v / scale - 1.0) * 1048576.0);
    return HighWord { word: (exponent << 20) | fraction, scale: scale };
}

// x - n * pi/2 as y0 + y1 with |y0| <= pi/4, for pi/4 < |x| < 1647100.
fn rem_pio2(x: f64) -> Reduction {
    let mut ax = x;
    if ax < 0.0 { ax = -ax; }
    assert ax < 1647100.0;
    // pio2_1, pio2_1t, pio2_2, pio2_2t, pio2_3 and pio2_3t split pi/2 as in fdlibm.
    if ax < 2.3561935424804688 {
        // |x| < 3pi/4: n is +-1. Near pi/2 (high word 0x3ff921fb), use 33+33+53 bits of pi.
        let near = ax >= 1.570796012878418 && ax < 1.5707969665527344;
        if x > 0.0 {
            let z = x - 1.5707963267341256;
            if !near {
                let first = z - 6.077100506506192e-11;
                return Reduction { n: 1, y0: first, y1: (z - first) - 6.077100506506192e-11 };
            }
            let z2 = z - 6.077100506303966e-11;
            let second = z2 - 2.0222662487959506e-21;
            return Reduction { n: 1, y0: second, y1: (z2 - second) - 2.0222662487959506e-21 };
        }
        let w1 = x + 1.5707963267341256;
        if !near {
            let low = w1 + 6.077100506506192e-11;
            return Reduction { n: -1, y0: low, y1: (w1 - low) + 6.077100506506192e-11 };
        }
        let w2 = w1 + 6.077100506303966e-11;
        let lower = w2 + 2.0222662487959506e-21;
        return Reduction { n: -1, y0: lower, y1: (w2 - lower) + 2.0222662487959506e-21 };
    }
    let mut t = ax;
    // invpio2 = 2/pi.
    let n = cast<i32>(t * 0.6366197723675814 + 0.5);
    let nf = cast<f64>(n);
    let mut r = t - nf * 1.5707963267341256;
    let mut w = nf * 6.077100506506192e-11;
    let ix = high_word(ax);
    // fdlibm's npio2_hw[n - 1] is the high word of n * pi/2 rounded to a double.
    let mut quick = false;
    if n < 32 { quick = ix.word != high_word(nf * 1.5707963267948966).word; }
    let mut y0 = r - w;
    if !quick {
        let mut ay = y0;
        if ay < 0.0 { ay = -ay; }
        // The exponents of x and y0 differ by more than 16: cancellation, refine.
        if ay < ix.scale * 1.52587890625e-5 {
            t = r;
            w = nf * 6.077100506303966e-11;
            r = t - w;
            w = nf * 2.0222662487959506e-21 - ((t - r) - w);
            y0 = r - w;
            ay = y0;
            if ay < 0.0 { ay = -ay; }
            // More than 49: a third round covers all cases.
            if ay < ix.scale * 1.7763568394002505e-15 {
                t = r;
                w = nf * 2.0222662487111665e-21;
                r = t - w;
                w = nf * 8.4784276603689e-32 - ((t - r) - w);
                y0 = r - w;
            }
        }
    }
    let y1 = (r - y0) - w;
    if x < 0.0 { return Reduction { n: -n, y0: -y0, y1: -y1 }; }
    return Reduction { n: n, y0: y0, y1: y1 };
}

fn sine(x: f64) -> f64 {
    let mut ax = x;
    if ax < 0.0 { ax = -ax; }
    // |x| ~<= pi/4 (high word at most 0x3fe921fb).
    if ax < 0.7853984832763672 { return kernel_sin(x, 0.0, 0); }
    let reduced = rem_pio2(x);
    let quadrant = reduced.n & 3;
    if quadrant == 0 { return kernel_sin(reduced.y0, reduced.y1, 1); }
    if quadrant == 1 { return kernel_cos(reduced.y0, reduced.y1); }
    if quadrant == 2 { return -kernel_sin(reduced.y0, reduced.y1, 1); }
    return -kernel_cos(reduced.y0, reduced.y1);
}

fn cosine(x: f64) -> f64 {
    let mut ax = x;
    if ax < 0.0 { ax = -ax; }
    if ax < 0.7853984832763672 { return kernel_cos(x, 0.0); }
    let reduced = rem_pio2(x);
    let quadrant = reduced.n & 3;
    if quadrant == 0 { return kernel_cos(reduced.y0, reduced.y1); }
    if quadrant == 1 { return -kernel_sin(reduced.y0, reduced.y1, 1); }
    if quadrant == 2 { return -kernel_cos(reduced.y0, reduced.y1); }
    return kernel_sin(reduced.y0, reduced.y1, 1);
}

fn v2_plus(a: Vector2D, b: Vector2D) -> Vector2D { return Vector2D { x: a.x + b.x, y: a.y + b.y }; }
fn v2_minus(a: Vector2D, b: Vector2D) -> Vector2D { return Vector2D { x: a.x - b.x, y: a.y - b.y }; }

fn compare_numbers(a: f64, b: f64) -> i32 {
    if a == b { return 0; }
    if a < b { return -1; }
    if a > b { return 1; }
    // We say that NaN is smaller than non-NaN.
    if a == a { return 1; }
    return -1;
}

fn v2_compare(a: Vector2D, b: Vector2D) -> i32 {
    let result = compare_numbers(a.x, b.x);
    if result != 0 { return result; }
    return compare_numbers(a.y, b.y);
}

fn v3_plus(a: Vector3D, b: Vector3D) -> Vector3D { return Vector3D { x: a.x + b.x, y: a.y + b.y, z: a.z + b.z }; }
fn v3_minus(a: Vector3D, b: Vector3D) -> Vector3D { return Vector3D { x: a.x - b.x, y: a.y - b.y, z: a.z - b.z }; }
fn v3_dot(a: Vector3D, b: Vector3D) -> f64 { return a.x * b.x + a.y * b.y + a.z * b.z; }
fn v3_squared_magnitude(a: Vector3D) -> f64 { return v3_dot(a, a); }
fn v3_magnitude(a: Vector3D) -> f64 { return al_sqrt_f64(v3_squared_magnitude(a)); }
fn v3_times(a: Vector3D, amount: f64) -> Vector3D { return Vector3D { x: a.x * amount, y: a.y * amount, z: a.z * amount }; }

fn call_sign_compare(a: CallSign, b: CallSign) -> i32 {
    if a.value == b.value { return 0; }
    if a.value < b.value { return -1; }
    return 1;
}

// ---- RedBlackTree keyed by CallSign ----

fn call_tree_new() -> CallTree { return CallTree { nodes: arena_new(), root: None }; }

fn call_is(link: Option<Handle<CallNode>>, node: Handle<CallNode>) -> bool {
    match link {
        Some(other) => { return other == node; }
        None => { return false; }
    }
}

fn call_same(a: Option<Handle<CallNode>>, b: Option<Handle<CallNode>>) -> bool {
    match a {
        Some(node) => { return call_is(b, node); }
        None => { return is_none(b); }
    }
}

fn call_is_black(in t: CallTree, link: Option<Handle<CallNode>>) -> bool {
    match link {
        Some(node) => { return t.nodes[node].color == Color::Black; }
        None => { return true; }
    }
}

fn call_minimum(in t: CallTree, start: Handle<CallNode>) -> Handle<CallNode> {
    let mut current = start;
    while is_some(t.nodes[current].left) {
        current = unwrap(t.nodes[current].left);
    }
    return current;
}

fn call_successor(in t: CallTree, node: Handle<CallNode>) -> Option<Handle<CallNode>> {
    match t.nodes[node].right {
        Some(right) => { return Some(call_minimum(in t, right)); }
        None => {}
    }
    let mut x = node;
    let mut y = t.nodes[node].parent;
    while is_some(y) && call_is(t.nodes[unwrap(y)].right, x) {
        x = unwrap(y);
        y = t.nodes[x].parent;
    }
    return y;
}

fn call_tree_insert(inout t: CallTree, key: CallSign, value: Vector3D) -> CallInsert {
    let mut y: Option<Handle<CallNode>> = None;
    let mut x = t.root;
    while is_some(x) {
        let node = unwrap(x);
        y = x;
        let comparison = call_sign_compare(key, t.nodes[node].key);
        if comparison < 0 {
            x = t.nodes[node].left;
        } else if comparison > 0 {
            x = t.nodes[node].right;
        } else {
            let old = t.nodes[node].value;
            t.nodes[node].value = value;
            return CallInsert { is_new_entry: false, new_node: None, old_value: old };
        }
    }
    let z = arena_alloc(inout t.nodes, CallNode {
        key: key, value: value, left: None, right: None, parent: y, color: Color::Red,
    });
    match y {
        None => { t.root = Some(z); }
        Some(parent) => {
            if call_sign_compare(key, t.nodes[parent].key) < 0 {
                t.nodes[parent].left = Some(z);
            } else {
                t.nodes[parent].right = Some(z);
            }
        }
    }
    return CallInsert { is_new_entry: true, new_node: Some(z), old_value: Vector3D { x: 0.0, y: 0.0, z: 0.0 } };
}

fn call_left_rotate(inout t: CallTree, x: Handle<CallNode>) -> Handle<CallNode> {
    let y = unwrap(t.nodes[x].right);
    // Turn y's left subtree into x's right subtree.
    t.nodes[x].right = t.nodes[y].left;
    match t.nodes[y].left {
        Some(child) => { t.nodes[child].parent = Some(x); }
        None => {}
    }
    // Link x's parent to y.
    t.nodes[y].parent = t.nodes[x].parent;
    match t.nodes[x].parent {
        None => { t.root = Some(y); }
        Some(parent) => {
            if call_is(t.nodes[parent].left, x) {
                t.nodes[parent].left = Some(y);
            } else {
                t.nodes[parent].right = Some(y);
            }
        }
    }
    // Put x on y's left.
    t.nodes[y].left = Some(x);
    t.nodes[x].parent = Some(y);
    return y;
}

fn call_right_rotate(inout t: CallTree, y: Handle<CallNode>) -> Handle<CallNode> {
    let x = unwrap(t.nodes[y].left);
    // Turn x's right subtree into y's left subtree.
    t.nodes[y].left = t.nodes[x].right;
    match t.nodes[x].right {
        Some(child) => { t.nodes[child].parent = Some(y); }
        None => {}
    }
    // Link y's parent to x.
    t.nodes[x].parent = t.nodes[y].parent;
    match t.nodes[y].parent {
        None => { t.root = Some(x); }
        Some(parent) => {
            if call_is(t.nodes[parent].left, y) {
                t.nodes[parent].left = Some(x);
            } else {
                t.nodes[parent].right = Some(x);
            }
        }
    }
    t.nodes[x].right = Some(y);
    t.nodes[y].parent = Some(x);
    return x;
}

fn call_put(inout t: CallTree, key: CallSign, value: Vector3D) -> Option<Vector3D> {
    let insertion = call_tree_insert(inout t, key, value);
    if !insertion.is_new_entry { return Some(insertion.old_value); }
    let mut x = unwrap(insertion.new_node);
    while !call_is(t.root, x) && t.nodes[unwrap(t.nodes[x].parent)].color == Color::Red {
        let parent = unwrap(t.nodes[x].parent);
        let grandparent = unwrap(t.nodes[parent].parent);
        if call_is(t.nodes[grandparent].left, parent) {
            let uncle = t.nodes[grandparent].right;
            if !call_is_black(in t, uncle) {
                // Case 1
                t.nodes[parent].color = Color::Black;
                t.nodes[unwrap(uncle)].color = Color::Black;
                t.nodes[grandparent].color = Color::Red;
                x = grandparent;
            } else {
                if call_is(t.nodes[parent].right, x) {
                    // Case 2
                    x = parent;
                    call_left_rotate(inout t, x);
                }
                // Case 3
                let top = unwrap(t.nodes[x].parent);
                let above = unwrap(t.nodes[top].parent);
                t.nodes[top].color = Color::Black;
                t.nodes[above].color = Color::Red;
                call_right_rotate(inout t, above);
            }
        } else {
            // Same as the "then" clause with "right" and "left" exchanged.
            let uncle = t.nodes[grandparent].left;
            if !call_is_black(in t, uncle) {
                // Case 1
                t.nodes[parent].color = Color::Black;
                t.nodes[unwrap(uncle)].color = Color::Black;
                t.nodes[grandparent].color = Color::Red;
                x = grandparent;
            } else {
                if call_is(t.nodes[parent].left, x) {
                    // Case 2
                    x = parent;
                    call_right_rotate(inout t, x);
                }
                // Case 3
                let top = unwrap(t.nodes[x].parent);
                let above = unwrap(t.nodes[top].parent);
                t.nodes[top].color = Color::Black;
                t.nodes[above].color = Color::Red;
                call_left_rotate(inout t, above);
            }
        }
    }
    let root = unwrap(t.root);
    t.nodes[root].color = Color::Black;
    return None;
}

fn call_remove_fixup(inout t: CallTree, start: Option<Handle<CallNode>>, start_parent: Option<Handle<CallNode>>) -> void {
    let mut x = start;
    let mut x_parent = start_parent;
    while !call_same(x, t.root) && call_is_black(in t, x) {
        let parent = unwrap(x_parent);
        if call_same(x, t.nodes[parent].left) {
            // The properties of the red-black tree guarantee that w is not null.
            let mut w = unwrap(t.nodes[parent].right);
            if t.nodes[w].color == Color::Red {
                // Case 1
                t.nodes[w].color = Color::Black;
                t.nodes[parent].color = Color::Red;
                call_left_rotate(inout t, parent);
                w = unwrap(t.nodes[parent].right);
            }
            if call_is_black(in t, t.nodes[w].left) && call_is_black(in t, t.nodes[w].right) {
                // Case 2
                t.nodes[w].color = Color::Red;
                x = Some(parent);
                x_parent = t.nodes[parent].parent;
            } else {
                if call_is_black(in t, t.nodes[w].right) {
                    // Case 3
                    t.nodes[unwrap(t.nodes[w].left)].color = Color::Black;
                    t.nodes[w].color = Color::Red;
                    call_right_rotate(inout t, w);
                    w = unwrap(t.nodes[parent].right);
                }
                // Case 4
                t.nodes[w].color = t.nodes[parent].color;
                t.nodes[parent].color = Color::Black;
                match t.nodes[w].right {
                    Some(right) => { t.nodes[right].color = Color::Black; }
                    None => {}
                }
                call_left_rotate(inout t, parent);
                x = t.root;
                x_parent = t.nodes[unwrap(x)].parent;
            }
        } else {
            // Same as the "then" clause with "right" and "left" exchanged.
            let mut w = unwrap(t.nodes[parent].left);
            if t.nodes[w].color == Color::Red {
                // Case 1
                t.nodes[w].color = Color::Black;
                t.nodes[parent].color = Color::Red;
                call_right_rotate(inout t, parent);
                w = unwrap(t.nodes[parent].left);
            }
            if call_is_black(in t, t.nodes[w].right) && call_is_black(in t, t.nodes[w].left) {
                // Case 2
                t.nodes[w].color = Color::Red;
                x = Some(parent);
                x_parent = t.nodes[parent].parent;
            } else {
                if call_is_black(in t, t.nodes[w].left) {
                    // Case 3
                    t.nodes[unwrap(t.nodes[w].right)].color = Color::Black;
                    t.nodes[w].color = Color::Red;
                    call_left_rotate(inout t, w);
                    w = unwrap(t.nodes[parent].left);
                }
                // Case 4
                t.nodes[w].color = t.nodes[parent].color;
                t.nodes[parent].color = Color::Black;
                match t.nodes[w].left {
                    Some(left) => { t.nodes[left].color = Color::Black; }
                    None => {}
                }
                call_right_rotate(inout t, parent);
                x = t.root;
                x_parent = t.nodes[unwrap(x)].parent;
            }
        }
    }
    match x {
        Some(node) => { t.nodes[node].color = Color::Black; }
        None => {}
    }
}

fn call_find_node(in t: CallTree, key: CallSign) -> Option<Handle<CallNode>> {
    let mut current = t.root;
    while is_some(current) {
        let node = unwrap(current);
        let comparison = call_sign_compare(key, t.nodes[node].key);
        if comparison == 0 { return current; }
        if comparison < 0 {
            current = t.nodes[node].left;
        } else {
            current = t.nodes[node].right;
        }
    }
    return None;
}

fn call_get(in t: CallTree, key: CallSign) -> Option<Vector3D> {
    match call_find_node(in t, key) {
        Some(node) => { return Some(t.nodes[node].value); }
        None => { return None; }
    }
}

// The removed node is returned to the arena, where AWFY's managed versions leave it to the
// collector.
fn call_remove(inout t: CallTree, key: CallSign) -> Option<Vector3D> {
    let found = call_find_node(in t, key);
    if is_none(found) { return None; }
    let z = unwrap(found);
    // y is the node to be unlinked from the tree.
    let mut y = z;
    if is_some(t.nodes[z].left) && is_some(t.nodes[z].right) {
        y = unwrap(call_successor(in t, z));
    }
    // x is the child of y which might replace y in the tree; it might be null.
    let mut x = t.nodes[y].right;
    if is_some(t.nodes[y].left) { x = t.nodes[y].left; }
    let mut x_parent = t.nodes[y].parent;
    match x {
        Some(child) => {
            t.nodes[child].parent = t.nodes[y].parent;
            x_parent = t.nodes[child].parent;
        }
        None => {}
    }
    match t.nodes[y].parent {
        None => { t.root = x; }
        Some(parent) => {
            if call_is(t.nodes[parent].left, y) {
                t.nodes[parent].left = x;
            } else {
                t.nodes[parent].right = x;
            }
        }
    }
    if y != z {
        if t.nodes[y].color == Color::Black { call_remove_fixup(inout t, x, x_parent); }
        t.nodes[y].parent = t.nodes[z].parent;
        t.nodes[y].color = t.nodes[z].color;
        t.nodes[y].left = t.nodes[z].left;
        t.nodes[y].right = t.nodes[z].right;
        match t.nodes[z].left {
            Some(left) => { t.nodes[left].parent = Some(y); }
            None => {}
        }
        match t.nodes[z].right {
            Some(right) => { t.nodes[right].parent = Some(y); }
            None => {}
        }
        match t.nodes[z].parent {
            Some(parent) => {
                if call_is(t.nodes[parent].left, z) {
                    t.nodes[parent].left = Some(y);
                } else {
                    t.nodes[parent].right = Some(y);
                }
            }
            None => { t.root = Some(y); }
        }
    } else if t.nodes[y].color == Color::Black {
        call_remove_fixup(inout t, x, x_parent);
    }
    let value = t.nodes[z].value;
    arena_free(inout t.nodes, z);
    return Some(value);
}

// ---- RedBlackTree keyed by Vector2D ----

fn voxel_tree_new() -> VoxelTree { return VoxelTree { nodes: arena_new(), root: None }; }

fn voxel_is(link: Option<Handle<VoxelNode>>, node: Handle<VoxelNode>) -> bool {
    match link {
        Some(other) => { return other == node; }
        None => { return false; }
    }
}

fn voxel_same(a: Option<Handle<VoxelNode>>, b: Option<Handle<VoxelNode>>) -> bool {
    match a {
        Some(node) => { return voxel_is(b, node); }
        None => { return is_none(b); }
    }
}

fn voxel_is_black(in t: VoxelTree, link: Option<Handle<VoxelNode>>) -> bool {
    match link {
        Some(node) => { return t.nodes[node].color == Color::Black; }
        None => { return true; }
    }
}

fn voxel_minimum(in t: VoxelTree, start: Handle<VoxelNode>) -> Handle<VoxelNode> {
    let mut current = start;
    while is_some(t.nodes[current].left) {
        current = unwrap(t.nodes[current].left);
    }
    return current;
}

fn voxel_successor(in t: VoxelTree, node: Handle<VoxelNode>) -> Option<Handle<VoxelNode>> {
    match t.nodes[node].right {
        Some(right) => { return Some(voxel_minimum(in t, right)); }
        None => {}
    }
    let mut x = node;
    let mut y = t.nodes[node].parent;
    while is_some(y) && voxel_is(t.nodes[unwrap(y)].right, x) {
        x = unwrap(y);
        y = t.nodes[x].parent;
    }
    return y;
}

fn voxel_tree_insert(inout t: VoxelTree, key: Vector2D, value: usize) -> VoxelInsert {
    let mut y: Option<Handle<VoxelNode>> = None;
    let mut x = t.root;
    while is_some(x) {
        let node = unwrap(x);
        y = x;
        let comparison = v2_compare(key, t.nodes[node].key);
        if comparison < 0 {
            x = t.nodes[node].left;
        } else if comparison > 0 {
            x = t.nodes[node].right;
        } else {
            let old = t.nodes[node].value;
            t.nodes[node].value = value;
            return VoxelInsert { is_new_entry: false, new_node: None, old_value: old };
        }
    }
    let z = arena_alloc(inout t.nodes, VoxelNode {
        key: key, value: value, left: None, right: None, parent: y, color: Color::Red,
    });
    match y {
        None => { t.root = Some(z); }
        Some(parent) => {
            if v2_compare(key, t.nodes[parent].key) < 0 {
                t.nodes[parent].left = Some(z);
            } else {
                t.nodes[parent].right = Some(z);
            }
        }
    }
    return VoxelInsert { is_new_entry: true, new_node: Some(z), old_value: 0 };
}

fn voxel_left_rotate(inout t: VoxelTree, x: Handle<VoxelNode>) -> Handle<VoxelNode> {
    let y = unwrap(t.nodes[x].right);
    // Turn y's left subtree into x's right subtree.
    t.nodes[x].right = t.nodes[y].left;
    match t.nodes[y].left {
        Some(child) => { t.nodes[child].parent = Some(x); }
        None => {}
    }
    // Link x's parent to y.
    t.nodes[y].parent = t.nodes[x].parent;
    match t.nodes[x].parent {
        None => { t.root = Some(y); }
        Some(parent) => {
            if voxel_is(t.nodes[parent].left, x) {
                t.nodes[parent].left = Some(y);
            } else {
                t.nodes[parent].right = Some(y);
            }
        }
    }
    // Put x on y's left.
    t.nodes[y].left = Some(x);
    t.nodes[x].parent = Some(y);
    return y;
}

fn voxel_right_rotate(inout t: VoxelTree, y: Handle<VoxelNode>) -> Handle<VoxelNode> {
    let x = unwrap(t.nodes[y].left);
    // Turn x's right subtree into y's left subtree.
    t.nodes[y].left = t.nodes[x].right;
    match t.nodes[x].right {
        Some(child) => { t.nodes[child].parent = Some(y); }
        None => {}
    }
    // Link y's parent to x.
    t.nodes[x].parent = t.nodes[y].parent;
    match t.nodes[y].parent {
        None => { t.root = Some(x); }
        Some(parent) => {
            if voxel_is(t.nodes[parent].left, y) {
                t.nodes[parent].left = Some(x);
            } else {
                t.nodes[parent].right = Some(x);
            }
        }
    }
    t.nodes[x].right = Some(y);
    t.nodes[y].parent = Some(x);
    return x;
}

fn voxel_put(inout t: VoxelTree, key: Vector2D, value: usize) -> Option<usize> {
    let insertion = voxel_tree_insert(inout t, key, value);
    if !insertion.is_new_entry { return Some(insertion.old_value); }
    let mut x = unwrap(insertion.new_node);
    while !voxel_is(t.root, x) && t.nodes[unwrap(t.nodes[x].parent)].color == Color::Red {
        let parent = unwrap(t.nodes[x].parent);
        let grandparent = unwrap(t.nodes[parent].parent);
        if voxel_is(t.nodes[grandparent].left, parent) {
            let uncle = t.nodes[grandparent].right;
            if !voxel_is_black(in t, uncle) {
                // Case 1
                t.nodes[parent].color = Color::Black;
                t.nodes[unwrap(uncle)].color = Color::Black;
                t.nodes[grandparent].color = Color::Red;
                x = grandparent;
            } else {
                if voxel_is(t.nodes[parent].right, x) {
                    // Case 2
                    x = parent;
                    voxel_left_rotate(inout t, x);
                }
                // Case 3
                let top = unwrap(t.nodes[x].parent);
                let above = unwrap(t.nodes[top].parent);
                t.nodes[top].color = Color::Black;
                t.nodes[above].color = Color::Red;
                voxel_right_rotate(inout t, above);
            }
        } else {
            // Same as the "then" clause with "right" and "left" exchanged.
            let uncle = t.nodes[grandparent].left;
            if !voxel_is_black(in t, uncle) {
                // Case 1
                t.nodes[parent].color = Color::Black;
                t.nodes[unwrap(uncle)].color = Color::Black;
                t.nodes[grandparent].color = Color::Red;
                x = grandparent;
            } else {
                if voxel_is(t.nodes[parent].left, x) {
                    // Case 2
                    x = parent;
                    voxel_right_rotate(inout t, x);
                }
                // Case 3
                let top = unwrap(t.nodes[x].parent);
                let above = unwrap(t.nodes[top].parent);
                t.nodes[top].color = Color::Black;
                t.nodes[above].color = Color::Red;
                voxel_left_rotate(inout t, above);
            }
        }
    }
    let root = unwrap(t.root);
    t.nodes[root].color = Color::Black;
    return None;
}

fn voxel_remove_fixup(inout t: VoxelTree, start: Option<Handle<VoxelNode>>, start_parent: Option<Handle<VoxelNode>>) -> void {
    let mut x = start;
    let mut x_parent = start_parent;
    while !voxel_same(x, t.root) && voxel_is_black(in t, x) {
        let parent = unwrap(x_parent);
        if voxel_same(x, t.nodes[parent].left) {
            // The properties of the red-black tree guarantee that w is not null.
            let mut w = unwrap(t.nodes[parent].right);
            if t.nodes[w].color == Color::Red {
                // Case 1
                t.nodes[w].color = Color::Black;
                t.nodes[parent].color = Color::Red;
                voxel_left_rotate(inout t, parent);
                w = unwrap(t.nodes[parent].right);
            }
            if voxel_is_black(in t, t.nodes[w].left) && voxel_is_black(in t, t.nodes[w].right) {
                // Case 2
                t.nodes[w].color = Color::Red;
                x = Some(parent);
                x_parent = t.nodes[parent].parent;
            } else {
                if voxel_is_black(in t, t.nodes[w].right) {
                    // Case 3
                    t.nodes[unwrap(t.nodes[w].left)].color = Color::Black;
                    t.nodes[w].color = Color::Red;
                    voxel_right_rotate(inout t, w);
                    w = unwrap(t.nodes[parent].right);
                }
                // Case 4
                t.nodes[w].color = t.nodes[parent].color;
                t.nodes[parent].color = Color::Black;
                match t.nodes[w].right {
                    Some(right) => { t.nodes[right].color = Color::Black; }
                    None => {}
                }
                voxel_left_rotate(inout t, parent);
                x = t.root;
                x_parent = t.nodes[unwrap(x)].parent;
            }
        } else {
            // Same as the "then" clause with "right" and "left" exchanged.
            let mut w = unwrap(t.nodes[parent].left);
            if t.nodes[w].color == Color::Red {
                // Case 1
                t.nodes[w].color = Color::Black;
                t.nodes[parent].color = Color::Red;
                voxel_right_rotate(inout t, parent);
                w = unwrap(t.nodes[parent].left);
            }
            if voxel_is_black(in t, t.nodes[w].right) && voxel_is_black(in t, t.nodes[w].left) {
                // Case 2
                t.nodes[w].color = Color::Red;
                x = Some(parent);
                x_parent = t.nodes[parent].parent;
            } else {
                if voxel_is_black(in t, t.nodes[w].left) {
                    // Case 3
                    t.nodes[unwrap(t.nodes[w].right)].color = Color::Black;
                    t.nodes[w].color = Color::Red;
                    voxel_left_rotate(inout t, w);
                    w = unwrap(t.nodes[parent].left);
                }
                // Case 4
                t.nodes[w].color = t.nodes[parent].color;
                t.nodes[parent].color = Color::Black;
                match t.nodes[w].left {
                    Some(left) => { t.nodes[left].color = Color::Black; }
                    None => {}
                }
                voxel_right_rotate(inout t, parent);
                x = t.root;
                x_parent = t.nodes[unwrap(x)].parent;
            }
        }
    }
    match x {
        Some(node) => { t.nodes[node].color = Color::Black; }
        None => {}
    }
}

fn voxel_find_node(in t: VoxelTree, key: Vector2D) -> Option<Handle<VoxelNode>> {
    let mut current = t.root;
    while is_some(current) {
        let node = unwrap(current);
        let comparison = v2_compare(key, t.nodes[node].key);
        if comparison == 0 { return current; }
        if comparison < 0 {
            current = t.nodes[node].left;
        } else {
            current = t.nodes[node].right;
        }
    }
    return None;
}

fn voxel_get(in t: VoxelTree, key: Vector2D) -> Option<usize> {
    match voxel_find_node(in t, key) {
        Some(node) => { return Some(t.nodes[node].value); }
        None => { return None; }
    }
}

fn voxel_remove(inout t: VoxelTree, key: Vector2D) -> Option<usize> {
    let found = voxel_find_node(in t, key);
    if is_none(found) { return None; }
    let z = unwrap(found);
    // y is the node to be unlinked from the tree.
    let mut y = z;
    if is_some(t.nodes[z].left) && is_some(t.nodes[z].right) {
        y = unwrap(voxel_successor(in t, z));
    }
    // x is the child of y which might replace y in the tree; it might be null.
    let mut x = t.nodes[y].right;
    if is_some(t.nodes[y].left) { x = t.nodes[y].left; }
    let mut x_parent = t.nodes[y].parent;
    match x {
        Some(child) => {
            t.nodes[child].parent = t.nodes[y].parent;
            x_parent = t.nodes[child].parent;
        }
        None => {}
    }
    match t.nodes[y].parent {
        None => { t.root = x; }
        Some(parent) => {
            if voxel_is(t.nodes[parent].left, y) {
                t.nodes[parent].left = x;
            } else {
                t.nodes[parent].right = x;
            }
        }
    }
    if y != z {
        if t.nodes[y].color == Color::Black { voxel_remove_fixup(inout t, x, x_parent); }
        t.nodes[y].parent = t.nodes[z].parent;
        t.nodes[y].color = t.nodes[z].color;
        t.nodes[y].left = t.nodes[z].left;
        t.nodes[y].right = t.nodes[z].right;
        match t.nodes[z].left {
            Some(left) => { t.nodes[left].parent = Some(y); }
            None => {}
        }
        match t.nodes[z].right {
            Some(right) => { t.nodes[right].parent = Some(y); }
            None => {}
        }
        match t.nodes[z].parent {
            Some(parent) => {
                if voxel_is(t.nodes[parent].left, z) {
                    t.nodes[parent].left = Some(y);
                } else {
                    t.nodes[parent].right = Some(y);
                }
            }
            None => { t.root = Some(y); }
        }
    } else if t.nodes[y].color == Color::Black {
        voxel_remove_fixup(inout t, x, x_parent);
    }
    let value = t.nodes[z].value;
    arena_free(inout t.nodes, z);
    return Some(value);
}

// ---- Collision detection ----

fn delta(motion: Motion) -> Vector3D { return v3_minus(motion.pos_two, motion.pos_one); }

fn find_intersection(motion: Motion, other: Motion) -> Option<Vector3D> {
    let init1 = motion.pos_one;
    let init2 = other.pos_one;
    let vec1 = delta(motion);
    let vec2 = delta(other);
    // Constants.PROXIMITY_RADIUS
    let radius = 1.0;
    // This test is not a geometrical 3D intersection test: it assumes that both aircraft move
    // at constant speed over the tested interval and looks for times when they are closer than
    // radius. a = (V2 - V1)^T * (V2 - V1).
    let a = v3_squared_magnitude(v3_minus(vec2, vec1));
    if a != 0.0 {
        // Solve 0 = c + b v + a v^2 for the times when the planes are exactly radius apart.
        let b = 2.0 * v3_dot(v3_minus(init1, init2), v3_minus(vec1, vec2));
        let c = -radius * radius + v3_squared_magnitude(v3_minus(init2, init1));
        let discr = b * b - 4.0 * a * c;
        if discr < 0.0 { return None; }
        let v1 = (-b - al_sqrt_f64(discr)) / (2.0 * a);
        let v2 = (-b + al_sqrt_f64(discr)) / (2.0 * a);
        if v1 <= v2 && ((v1 <= 1.0 && 1.0 <= v2) || (v1 <= 0.0 && 0.0 <= v2) || (0.0 <= v1 && v2 <= 1.0)) {
            // Pick a good "time" at which to report the collision: the start of the frame if it
            // began earlier, otherwise its first moment.
            let mut v = 0.0;
            if v1 <= 0.0 {
                v = 0.0;
            } else {
                v = v1;
            }
            let result1 = v3_plus(init1, v3_times(vec1, v));
            let result2 = v3_plus(init2, v3_times(vec2, v));
            let result = v3_times(v3_plus(result1, result2), 0.5);
            // Constants MIN_X, MAX_X, MIN_Y, MAX_Y, MIN_Z and MAX_Z.
            if result.x >= 0.0 && result.x <= 1000.0 && result.y >= 0.0 && result.y <= 1000.0
                && result.z >= 0.0 && result.z <= 10.0 {
                return Some(result);
            }
        }
        return None;
    }
    // The planes have the same speed and move in parallel (or not at all), so their distance
    // is constant: dist = || i2 - i1 ||.
    let dist = v3_magnitude(v3_minus(init2, init1));
    if dist <= radius { return Some(v3_times(v3_plus(init1, init2), 0.5)); }
    return None;
}

fn is_in_voxel(voxel: Vector2D, motion: Motion) -> bool {
    if voxel.x > 1000.0 || voxel.x < 0.0 || voxel.y > 1000.0 || voxel.y < 0.0 { return false; }
    let init = motion.pos_one;
    let fin = motion.pos_two;
    // Constants.GOOD_VOXEL_SIZE and Constants.PROXIMITY_RADIUS / 2.0.
    let v_s = 2.0;
    let r = 1.0 / 2.0;
    let v_x = voxel.x;
    let x0 = init.x;
    let xv = fin.x - init.x;
    let v_y = voxel.y;
    let y0 = init.y;
    let yv = fin.y - init.y;
    let mut low_x = (v_x - r - x0) / xv;
    let mut high_x = (v_x + v_s + r - x0) / xv;
    if xv < 0.0 {
        let tmp = low_x;
        low_x = high_x;
        high_x = tmp;
    }
    let mut low_y = (v_y - r - y0) / yv;
    let mut high_y = (v_y + v_s + r - y0) / yv;
    if yv < 0.0 {
        let tmp = low_y;
        low_y = high_y;
        high_y = tmp;
    }
    return ((xv == 0.0 && v_x <= x0 + r && x0 - r <= v_x + v_s) // no motion in x
            || (low_x <= 1.0 && 1.0 <= high_x) || (low_x <= 0.0 && 0.0 <= high_x)
            || (0.0 <= low_x && high_x <= 1.0))
        && ((yv == 0.0 && v_y <= y0 + r && y0 - r <= v_y + v_s) // no motion in y
            || ((low_y <= 1.0 && 1.0 <= high_y) || (low_y <= 0.0 && 0.0 <= high_y)
                || (0.0 <= low_y && high_y <= 1.0)))
        && (xv == 0.0 || yv == 0.0 // no motion in x or y or both
            || (low_y <= high_x && high_x <= high_y)
            || (low_y <= low_x && low_x <= high_y)
            || (low_x <= low_y && high_y <= high_x));
}

fn put_into_map(inout voxel_map: VoxelTree, inout lists: Seq<Seq<Motion>>, voxel: Vector2D, motion: Motion) -> void {
    match voxel_get(in voxel_map, voxel) {
        None => {
            let mut array: Seq<Motion> = seq_new();
            seq_push(inout array, motion);
            let index = seq_len(in lists);
            seq_push(inout lists, move array);
            voxel_put(inout voxel_map, voxel, index);
        }
        Some(index) => { seq_push(inout lists[index], motion); }
    }
}

fn recurse(inout voxel_map: VoxelTree, inout lists: Seq<Seq<Motion>>, inout seen: VoxelTree,
           next_voxel: Vector2D, motion: Motion) -> void {
    if !is_in_voxel(next_voxel, motion) { return; }
    // seen.put(nextVoxel, true) == true
    if is_some(voxel_put(inout seen, next_voxel, 0)) { return; }
    put_into_map(inout voxel_map, inout lists, next_voxel, motion);
    let horizontal = Vector2D { x: 2.0, y: 0.0 };
    let vertical = Vector2D { x: 0.0, y: 2.0 };
    recurse(inout voxel_map, inout lists, inout seen, v2_minus(next_voxel, horizontal), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_plus(next_voxel, horizontal), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_minus(next_voxel, vertical), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_plus(next_voxel, vertical), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_minus(v2_minus(next_voxel, horizontal), vertical), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_plus(v2_minus(next_voxel, horizontal), vertical), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_minus(v2_plus(next_voxel, horizontal), vertical), motion);
    recurse(inout voxel_map, inout lists, inout seen, v2_plus(v2_plus(next_voxel, horizontal), vertical), motion);
}

fn voxel_hash(position: Vector3D) -> Vector2D {
    let x_div = cast<i32>(position.x / 2.0);
    let y_div = cast<i32>(position.y / 2.0);
    let mut x = 2.0 * cast<f64>(x_div);
    let mut y = 2.0 * cast<f64>(y_div);
    if position.x < 0.0 { x -= 2.0; }
    if position.y < 0.0 { y -= 2.0; }
    return Vector2D { x: x, y: y };
}

fn draw_motion_on_voxel_map(inout voxel_map: VoxelTree, inout lists: Seq<Seq<Motion>>, motion: Motion) -> void {
    let mut seen = voxel_tree_new();
    recurse(inout voxel_map, inout lists, inout seen, voxel_hash(motion.pos_one), motion);
}

// The voxel map's values index lists; the result names the lists with more than one motion,
// in key order.
fn reduce_collision_set(in motions: Seq<Motion>, inout lists: Seq<Seq<Motion>>) -> Seq<usize> {
    let mut voxel_map = voxel_tree_new();
    for i in 0usize..seq_len(in motions) {
        draw_motion_on_voxel_map(inout voxel_map, inout lists, motions[i]);
    }
    let mut result: Seq<usize> = seq_new();
    match voxel_map.root {
        None => {}
        Some(root) => {
            let mut current = Some(voxel_minimum(in voxel_map, root));
            while is_some(current) {
                let node = unwrap(current);
                let index = voxel_map.nodes[node].value;
                if seq_len(in lists[index]) > 1 { seq_push(inout result, index); }
                current = voxel_successor(in voxel_map, node);
            }
        }
    }
    return move result;
}

fn handle_new_frame(inout detector: CollisionDetector, in frame: Seq<Aircraft>) -> Seq<Collision> {
    let mut motions: Seq<Motion> = seq_new();
    let mut seen = call_tree_new();
    for i in 0usize..seq_len(in frame) {
        let aircraft = frame[i];
        let old_position = call_put(inout detector.state, aircraft.callsign, aircraft.position);
        let new_position = aircraft.position;
        call_put(inout seen, aircraft.callsign, new_position);
        // Treat newly introduced aircraft as if they were stationary.
        seq_push(inout motions, Motion {
            callsign: aircraft.callsign, pos_one: unwrap_or(old_position, new_position), pos_two: new_position,
        });
    }
    // Remove aircraft that are no longer present.
    let mut to_remove: Seq<CallSign> = seq_new();
    match detector.state.root {
        None => {}
        Some(root) => {
            let mut current = Some(call_minimum(in detector.state, root));
            while is_some(current) {
                let node = unwrap(current);
                let key = detector.state.nodes[node].key;
                if is_none(call_get(in seen, key)) { seq_push(inout to_remove, key); }
                current = call_successor(in detector.state, node);
            }
        }
    }
    for i in 0usize..seq_len(in to_remove) {
        call_remove(inout detector.state, to_remove[i]);
    }
    let mut lists: Seq<Seq<Motion>> = seq_new();
    let all_reduced = reduce_collision_set(in motions, inout lists);
    let mut collisions: Seq<Collision> = seq_new();
    for k in 0usize..seq_len(in all_reduced) {
        let reduced = all_reduced[k];
        let size = seq_len(in lists[reduced]);
        for i in 0usize..size {
            let motion1 = lists[reduced][i];
            for j in (i + 1)..size {
                let motion2 = lists[reduced][j];
                match find_intersection(motion1, motion2) {
                    Some(position) => {
                        seq_push(inout collisions, Collision {
                            aircraft_a: motion1.callsign, aircraft_b: motion2.callsign, position: position,
                        });
                    }
                    None => {}
                }
            }
        }
    }
    return move collisions;
}

fn simulator_new(num_aircraft: u32) -> Simulator {
    let mut aircraft: Seq<CallSign> = seq_new();
    for i in 0u32..num_aircraft {
        seq_push(inout aircraft, CallSign { value: cast<i32>(i) });
    }
    return Simulator { aircraft: move aircraft };
}

fn simulate(in simulator: Simulator, time: f64) -> Seq<Aircraft> {
    let mut frame: Seq<Aircraft> = seq_new();
    let mut i = 0usize;
    while i < seq_len(in simulator.aircraft) {
        seq_push(inout frame, Aircraft {
            callsign: simulator.aircraft[i],
            position: Vector3D { x: time, y: cosine(time) * 2.0 + cast<f64>(i) * 3.0, z: 10.0 },
        });
        seq_push(inout frame, Aircraft {
            callsign: simulator.aircraft[i + 1],
            position: Vector3D { x: time, y: sine(time) * 2.0 + cast<f64>(i) * 3.0, z: 10.0 },
        });
        i += 2;
    }
    return move frame;
}

fn benchmark(num_aircrafts: u32) -> u64 {
    let simulator = simulator_new(num_aircrafts);
    let mut detector = CollisionDetector { state: call_tree_new() };
    let mut actual_collisions: u64 = 0;
    // numFrames = 200
    for i in 0i32..200i32 {
        let time = cast<f64>(i) / 10.0;
        let frame = simulate(in simulator, time);
        let collisions = handle_new_frame(inout detector, in frame);
        actual_collisions += cast<u64>(seq_len(in collisions));
    }
    return actual_collisions;
}

// AWFY's published counts. 500 and 1000 aircraft agree because only aircraft below
// Constants.MAX_Y can enter the voxel grid.
fn verify_result(actual_collisions: u64, num_aircrafts: u32) -> bool {
    if num_aircrafts == 1000 { return actual_collisions == 14484; }
    if num_aircrafts == 500 { return actual_collisions == 14484; }
    if num_aircrafts == 250 { return actual_collisions == 10830; }
    if num_aircrafts == 200 { return actual_collisions == 8655; }
    if num_aircrafts == 100 { return actual_collisions == 4305; }
    if num_aircrafts == 10 { return actual_collisions == 390; }
    if num_aircrafts == 2 { return actual_collisions == 42; }
    return false;
}

// One invocation is AWFY's inner benchmark loop: run the simulation and verify its count.
fn cd.step(inout state: State, _dt: f64) -> void {
    let actual = benchmark(state.size);
    assert verify_result(actual, state.size);
    state.checksum = actual;
}
