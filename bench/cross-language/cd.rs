// CD collision detector derived from Are We Fast Yet? (see AWFY-LICENSE.md).
// Red-black tree nodes live in a per-tree Vec and link by index (parents
// included); voxel map values index a per-frame Vec of motion lists.

const MIN_X: f64 = 0.0;
const MIN_Y: f64 = 0.0;
const MAX_X: f64 = 1000.0;
const MAX_Y: f64 = 1000.0;
const MIN_Z: f64 = 0.0;
const MAX_Z: f64 = 10.0;
const PROXIMITY_RADIUS: f64 = 1.0;
const GOOD_VOXEL_SIZE: f64 = PROXIMITY_RADIUS * 2.0;

trait Compare {
    fn compare_to(&self, other: &Self) -> i32;
}

#[derive(Clone, Copy)]
struct Vector2D {
    x: f64,
    y: f64,
}

fn compare_numbers(a: f64, b: f64) -> i32 {
    if a == b {
        return 0;
    }
    if a < b {
        return -1;
    }
    if a > b {
        return 1;
    }
    // We say that NaN is smaller than non-NaN.
    if a == a { 1 } else { -1 }
}

impl Vector2D {
    fn plus(self, other: Vector2D) -> Vector2D {
        Vector2D {
            x: self.x + other.x,
            y: self.y + other.y,
        }
    }

    fn minus(self, other: Vector2D) -> Vector2D {
        Vector2D {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }
}

impl Compare for Vector2D {
    fn compare_to(&self, other: &Self) -> i32 {
        let result = compare_numbers(self.x, other.x);
        if result != 0 {
            return result;
        }
        compare_numbers(self.y, other.y)
    }
}

#[derive(Clone, Copy)]
struct Vector3D {
    x: f64,
    y: f64,
    z: f64,
}

impl Vector3D {
    fn plus(self, o: Vector3D) -> Vector3D {
        Vector3D {
            x: self.x + o.x,
            y: self.y + o.y,
            z: self.z + o.z,
        }
    }

    fn minus(self, o: Vector3D) -> Vector3D {
        Vector3D {
            x: self.x - o.x,
            y: self.y - o.y,
            z: self.z - o.z,
        }
    }

    fn dot(self, o: Vector3D) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    fn squared_magnitude(self) -> f64 {
        self.dot(self)
    }

    fn magnitude(self) -> f64 {
        self.squared_magnitude().sqrt()
    }

    fn times(self, amount: f64) -> Vector3D {
        Vector3D {
            x: self.x * amount,
            y: self.y * amount,
            z: self.z * amount,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Color {
    Red,
    Black,
}

type Link = Option<usize>;

struct Node<K, V> {
    key: K,
    value: V,
    left: Link,
    right: Link,
    parent: Link,
    color: Color,
}

struct InsertResult<V> {
    is_new_entry: bool,
    new_node: Link,
    old_value: Option<V>,
}

// `remove` only unlinks a node; its slot stays in `nodes` until the tree is
// dropped, like the upstream trees free all nodes on destruction.
struct RedBlackTree<K, V> {
    nodes: Vec<Node<K, V>>,
    root: Link,
}

impl<K: Compare + Copy, V: Copy> RedBlackTree<K, V> {
    fn new() -> Self {
        RedBlackTree {
            nodes: Vec::new(),
            root: None,
        }
    }

    fn parent(&self, x: usize) -> usize {
        self.nodes[x].parent.expect("RedBlackTree: missing parent")
    }

    fn is_red(&self, x: Link) -> bool {
        x.is_some_and(|x| self.nodes[x].color == Color::Red)
    }

    fn tree_minimum(&self, x: usize) -> usize {
        let mut current = x;
        while let Some(left) = self.nodes[current].left {
            current = left;
        }
        current
    }

    fn successor(&self, node: usize) -> Link {
        let mut x = node;
        if let Some(right) = self.nodes[x].right {
            return Some(self.tree_minimum(right));
        }
        let mut y = self.nodes[x].parent;
        while let Some(p) = y {
            if self.nodes[p].right != Some(x) {
                break;
            }
            x = p;
            y = self.nodes[p].parent;
        }
        y
    }

    fn tree_insert(&mut self, key: K, value: V) -> InsertResult<V> {
        let mut y = None;
        let mut x = self.root;
        while let Some(xi) = x {
            y = x;
            let comparison_result = key.compare_to(&self.nodes[xi].key);
            if comparison_result < 0 {
                x = self.nodes[xi].left;
            } else if comparison_result > 0 {
                x = self.nodes[xi].right;
            } else {
                let old_value = std::mem::replace(&mut self.nodes[xi].value, value);
                return InsertResult {
                    is_new_entry: false,
                    new_node: None,
                    old_value: Some(old_value),
                };
            }
        }
        let z = self.nodes.len();
        self.nodes.push(Node {
            key,
            value,
            left: None,
            right: None,
            parent: y,
            color: Color::Red,
        });
        match y {
            None => self.root = Some(z),
            Some(yi) => {
                if key.compare_to(&self.nodes[yi].key) < 0 {
                    self.nodes[yi].left = Some(z);
                } else {
                    self.nodes[yi].right = Some(z);
                }
            }
        }
        InsertResult {
            is_new_entry: true,
            new_node: Some(z),
            old_value: None,
        }
    }

    fn left_rotate(&mut self, x: usize) -> usize {
        let y = self.nodes[x]
            .right
            .expect("RedBlackTree: missing right child");
        // Turn y's left subtree into x's right subtree.
        let y_left = self.nodes[y].left;
        self.nodes[x].right = y_left;
        if let Some(yl) = y_left {
            self.nodes[yl].parent = Some(x);
        }
        // Link x's parent to y.
        let x_parent = self.nodes[x].parent;
        self.nodes[y].parent = x_parent;
        match x_parent {
            None => self.root = Some(y),
            Some(p) => {
                if self.nodes[p].left == Some(x) {
                    self.nodes[p].left = Some(y);
                } else {
                    self.nodes[p].right = Some(y);
                }
            }
        }
        // Put x on y's left.
        self.nodes[y].left = Some(x);
        self.nodes[x].parent = Some(y);
        y
    }

    fn right_rotate(&mut self, y: usize) -> usize {
        let x = self.nodes[y]
            .left
            .expect("RedBlackTree: missing left child");
        // Turn x's right subtree into y's left subtree.
        let x_right = self.nodes[x].right;
        self.nodes[y].left = x_right;
        if let Some(xr) = x_right {
            self.nodes[xr].parent = Some(y);
        }
        // Link y's parent to x.
        let y_parent = self.nodes[y].parent;
        self.nodes[x].parent = y_parent;
        match y_parent {
            None => self.root = Some(x),
            Some(p) => {
                if self.nodes[p].left == Some(y) {
                    self.nodes[p].left = Some(x);
                } else {
                    self.nodes[p].right = Some(x);
                }
            }
        }
        self.nodes[x].right = Some(y);
        self.nodes[y].parent = Some(x);
        x
    }

    fn remove_fixup(&mut self, mut x: Link, mut x_parent: Link) {
        while x != self.root && !self.is_red(x) {
            let p = x_parent.expect("RedBlackTree: missing parent");
            if x == self.nodes[p].left {
                // w cannot be null by the red-black tree properties.
                let mut w = self.nodes[p].right.expect("RedBlackTree: missing sibling");
                if self.nodes[w].color == Color::Red {
                    // Case 1
                    self.nodes[w].color = Color::Black;
                    self.nodes[p].color = Color::Red;
                    self.left_rotate(p);
                    w = self.nodes[p].right.expect("RedBlackTree: missing sibling");
                }
                if !self.is_red(self.nodes[w].left) && !self.is_red(self.nodes[w].right) {
                    // Case 2
                    self.nodes[w].color = Color::Red;
                    x = Some(p);
                    x_parent = self.nodes[p].parent;
                } else {
                    if !self.is_red(self.nodes[w].right) {
                        // Case 3
                        let wl = self.nodes[w].left.expect("RedBlackTree: missing nephew");
                        self.nodes[wl].color = Color::Black;
                        self.nodes[w].color = Color::Red;
                        self.right_rotate(w);
                        w = self.nodes[p].right.expect("RedBlackTree: missing sibling");
                    }
                    // Case 4
                    self.nodes[w].color = self.nodes[p].color;
                    self.nodes[p].color = Color::Black;
                    if let Some(wr) = self.nodes[w].right {
                        self.nodes[wr].color = Color::Black;
                    }
                    self.left_rotate(p);
                    x = self.root;
                    x_parent = x.and_then(|r| self.nodes[r].parent);
                }
            } else {
                // Same as "then" clause with "right" and "left" exchanged.
                let mut w = self.nodes[p].left.expect("RedBlackTree: missing sibling");
                if self.nodes[w].color == Color::Red {
                    // Case 1
                    self.nodes[w].color = Color::Black;
                    self.nodes[p].color = Color::Red;
                    self.right_rotate(p);
                    w = self.nodes[p].left.expect("RedBlackTree: missing sibling");
                }
                if !self.is_red(self.nodes[w].right) && !self.is_red(self.nodes[w].left) {
                    // Case 2
                    self.nodes[w].color = Color::Red;
                    x = Some(p);
                    x_parent = self.nodes[p].parent;
                } else {
                    if !self.is_red(self.nodes[w].left) {
                        // Case 3
                        let wr = self.nodes[w].right.expect("RedBlackTree: missing nephew");
                        self.nodes[wr].color = Color::Black;
                        self.nodes[w].color = Color::Red;
                        self.left_rotate(w);
                        w = self.nodes[p].left.expect("RedBlackTree: missing sibling");
                    }
                    // Case 4
                    self.nodes[w].color = self.nodes[p].color;
                    self.nodes[p].color = Color::Black;
                    if let Some(wl) = self.nodes[w].left {
                        self.nodes[wl].color = Color::Black;
                    }
                    self.right_rotate(p);
                    x = self.root;
                    x_parent = x.and_then(|r| self.nodes[r].parent);
                }
            }
        }
        if let Some(xi) = x {
            self.nodes[xi].color = Color::Black;
        }
    }

    fn put(&mut self, key: K, value: V) -> Option<V> {
        let insertion_result = self.tree_insert(key, value);
        if !insertion_result.is_new_entry {
            return insertion_result.old_value;
        }
        let mut x = insertion_result
            .new_node
            .expect("RedBlackTree: missing new node");
        while Some(x) != self.root && self.nodes[self.parent(x)].color == Color::Red {
            let xp = self.parent(x);
            let xpp = self.parent(xp);
            if Some(xp) == self.nodes[xpp].left {
                match self.nodes[xpp].right {
                    Some(y) if self.nodes[y].color == Color::Red => {
                        // Case 1
                        self.nodes[xp].color = Color::Black;
                        self.nodes[y].color = Color::Black;
                        self.nodes[xpp].color = Color::Red;
                        x = xpp;
                    }
                    _ => {
                        if Some(x) == self.nodes[xp].right {
                            // Case 2
                            x = xp;
                            self.left_rotate(x);
                        }
                        // Case 3
                        let xp = self.parent(x);
                        let xpp = self.parent(xp);
                        self.nodes[xp].color = Color::Black;
                        self.nodes[xpp].color = Color::Red;
                        self.right_rotate(xpp);
                    }
                }
            } else {
                // Same as "then" clause with "right" and "left" exchanged.
                match self.nodes[xpp].left {
                    Some(y) if self.nodes[y].color == Color::Red => {
                        // Case 1
                        self.nodes[xp].color = Color::Black;
                        self.nodes[y].color = Color::Black;
                        self.nodes[xpp].color = Color::Red;
                        x = xpp;
                    }
                    _ => {
                        if Some(x) == self.nodes[xp].left {
                            // Case 2
                            x = xp;
                            self.right_rotate(x);
                        }
                        // Case 3
                        let xp = self.parent(x);
                        let xpp = self.parent(xp);
                        self.nodes[xp].color = Color::Black;
                        self.nodes[xpp].color = Color::Red;
                        self.left_rotate(xpp);
                    }
                }
            }
        }
        let root = self.root.expect("RedBlackTree: missing root");
        self.nodes[root].color = Color::Black;
        None
    }

    fn remove(&mut self, key: K) -> Option<V> {
        let z = self.find_node(key)?;
        // y is the node to be unlinked from the tree.
        let y = if self.nodes[z].left.is_none() || self.nodes[z].right.is_none() {
            z
        } else {
            self.successor(z).expect("RedBlackTree: missing successor")
        };
        // x is the child of y which might replace y in the tree; it may be null.
        let x = if self.nodes[y].left.is_some() {
            self.nodes[y].left
        } else {
            self.nodes[y].right
        };
        let y_parent = self.nodes[y].parent;
        if let Some(xi) = x {
            self.nodes[xi].parent = y_parent;
        }
        let x_parent = y_parent;
        match y_parent {
            None => self.root = x,
            Some(p) => {
                if self.nodes[p].left == Some(y) {
                    self.nodes[p].left = x;
                } else {
                    self.nodes[p].right = x;
                }
            }
        }
        if y != z {
            if self.nodes[y].color == Color::Black {
                self.remove_fixup(x, x_parent);
            }
            let (z_parent, z_color, z_left, z_right) = (
                self.nodes[z].parent,
                self.nodes[z].color,
                self.nodes[z].left,
                self.nodes[z].right,
            );
            self.nodes[y].parent = z_parent;
            self.nodes[y].color = z_color;
            self.nodes[y].left = z_left;
            self.nodes[y].right = z_right;
            if let Some(l) = z_left {
                self.nodes[l].parent = Some(y);
            }
            if let Some(r) = z_right {
                self.nodes[r].parent = Some(y);
            }
            match z_parent {
                Some(p) => {
                    if self.nodes[p].left == Some(z) {
                        self.nodes[p].left = Some(y);
                    } else {
                        self.nodes[p].right = Some(y);
                    }
                }
                None => self.root = Some(y),
            }
        } else if self.nodes[y].color == Color::Black {
            self.remove_fixup(x, x_parent);
        }
        Some(self.nodes[z].value)
    }

    fn get(&self, key: K) -> Option<&V> {
        self.find_node(key).map(|node| &self.nodes[node].value)
    }

    fn for_each(&self, mut f: impl FnMut(K, V)) {
        let Some(root) = self.root else { return };
        let mut current = Some(self.tree_minimum(root));
        while let Some(c) = current {
            f(self.nodes[c].key, self.nodes[c].value);
            current = self.successor(c);
        }
    }

    fn find_node(&self, key: K) -> Link {
        let mut current = self.root;
        while let Some(c) = current {
            let comparison_result = key.compare_to(&self.nodes[c].key);
            if comparison_result == 0 {
                return current;
            }
            current = if comparison_result < 0 {
                self.nodes[c].left
            } else {
                self.nodes[c].right
            };
        }
        None
    }
}

#[derive(Clone, Copy)]
struct CallSign(i32);

impl Compare for CallSign {
    fn compare_to(&self, other: &Self) -> i32 {
        if self.0 == other.0 {
            0
        } else if self.0 < other.0 {
            -1
        } else {
            1
        }
    }
}

// Upstream records the collision details; the benchmark only counts them.
#[allow(dead_code)]
#[derive(Clone, Copy)]
struct Collision {
    aircraft_a: CallSign,
    aircraft_b: CallSign,
    position: Vector3D,
}

#[derive(Clone, Copy)]
struct Motion {
    callsign: CallSign,
    pos_one: Vector3D,
    pos_two: Vector3D,
}

impl Motion {
    fn delta(&self) -> Vector3D {
        self.pos_two.minus(self.pos_one)
    }

    fn find_intersection(&self, other: &Motion) -> Option<Vector3D> {
        let init1 = self.pos_one;
        let init2 = other.pos_one;
        let vec1 = self.delta();
        let vec2 = other.delta();
        let radius = PROXIMITY_RADIUS;

        // a = (V2 - V1)^T * (V2 - V1)
        let a = vec2.minus(vec1).squared_magnitude();
        if a != 0.0 {
            // Solve 0 = c + bv + av^2 for the times at which the moving points
            // are exactly r apart.
            // b = 2 * <I1-I2, V1-V2>
            let b = 2.0 * init1.minus(init2).dot(vec1.minus(vec2));
            // c = -r^2 + (I2 - I1)^T * (I2 - I1)
            let c = -radius * radius + init2.minus(init1).squared_magnitude();
            let discr = b * b - 4.0 * a * c;
            if discr < 0.0 {
                return None;
            }
            let v1 = (-b - discr.sqrt()) / (2.0 * a);
            let v2 = (-b + discr.sqrt()) / (2.0 * a);
            if v1 <= v2
                && ((v1 <= 1.0 && 1.0 <= v2)
                    || (v1 <= 0.0 && 0.0 <= v2)
                    || (0.0 <= v1 && v2 <= 1.0))
            {
                // Report a collision that started before this frame at the
                // start of the frame, otherwise at the moment it started.
                let v = if v1 <= 0.0 { 0.0 } else { v1 };
                let result1 = init1.plus(vec1.times(v));
                let result2 = init2.plus(vec2.times(v));
                let result = result1.plus(result2).times(0.5);
                if result.x >= MIN_X
                    && result.x <= MAX_X
                    && result.y >= MIN_Y
                    && result.y <= MAX_Y
                    && result.z >= MIN_Z
                    && result.z <= MAX_Z
                {
                    return Some(result);
                }
            }
            return None;
        }
        // The planes move in parallel at the same speed (or not at all), so
        // their distance is constant: dist = || i2 - i1 ||.
        let dist = init2.minus(init1).magnitude();
        if dist <= radius {
            return Some(init1.plus(init2).times(0.5));
        }
        None
    }
}

#[derive(Clone, Copy)]
struct Aircraft {
    callsign: CallSign,
    position: Vector3D,
}

const HORIZONTAL: Vector2D = Vector2D {
    x: GOOD_VOXEL_SIZE,
    y: 0.0,
};
const VERTICAL: Vector2D = Vector2D {
    x: 0.0,
    y: GOOD_VOXEL_SIZE,
};

fn is_in_voxel(voxel: Vector2D, motion: &Motion) -> bool {
    if voxel.x > MAX_X || voxel.x < MIN_X || voxel.y > MAX_Y || voxel.y < MIN_Y {
        return false;
    }

    let init = motion.pos_one;
    let fin = motion.pos_two;

    let v_s = GOOD_VOXEL_SIZE;
    let r = PROXIMITY_RADIUS / 2.0;

    let v_x = voxel.x;
    let x0 = init.x;
    let xv = fin.x - init.x;

    let v_y = voxel.y;
    let y0 = init.y;
    let yv = fin.y - init.y;

    let mut low_x = (v_x - r - x0) / xv;
    let mut high_x = (v_x + v_s + r - x0) / xv;
    if xv < 0.0 {
        std::mem::swap(&mut low_x, &mut high_x);
    }

    let mut low_y = (v_y - r - y0) / yv;
    let mut high_y = (v_y + v_s + r - y0) / yv;
    if yv < 0.0 {
        std::mem::swap(&mut low_y, &mut high_y);
    }

    ((xv == 0.0 && v_x <= x0 + r && x0 - r <= v_x + v_s) // no motion in x
        || (low_x <= 1.0 && 1.0 <= high_x)
        || (low_x <= 0.0 && 0.0 <= high_x)
        || (0.0 <= low_x && high_x <= 1.0))
        && ((yv == 0.0 && v_y <= y0 + r && y0 - r <= v_y + v_s) // no motion in y
            || ((low_y <= 1.0 && 1.0 <= high_y)
                || (low_y <= 0.0 && 0.0 <= high_y)
                || (0.0 <= low_y && high_y <= 1.0)))
        && (xv == 0.0
            || yv == 0.0 // no motion in x or y or both
            || (low_y <= high_x && high_x <= high_y)
            || (low_y <= low_x && low_x <= high_y)
            || (low_x <= low_y && high_y <= high_x))
}

fn put_into_map(
    voxel_map: &mut RedBlackTree<Vector2D, usize>,
    lists: &mut Vec<Vec<Motion>>,
    voxel: Vector2D,
    motion: &Motion,
) {
    match voxel_map.get(voxel).copied() {
        None => {
            lists.push(vec![*motion]);
            voxel_map.put(voxel, lists.len() - 1);
        }
        Some(list) => lists[list].push(*motion),
    }
}

fn recurse(
    voxel_map: &mut RedBlackTree<Vector2D, usize>,
    lists: &mut Vec<Vec<Motion>>,
    seen: &mut RedBlackTree<Vector2D, bool>,
    next_voxel: Vector2D,
    motion: &Motion,
) {
    if !is_in_voxel(next_voxel, motion) {
        return;
    }
    if seen.put(next_voxel, true) == Some(true) {
        return;
    }
    put_into_map(voxel_map, lists, next_voxel, motion);

    recurse(voxel_map, lists, seen, next_voxel.minus(HORIZONTAL), motion);
    recurse(voxel_map, lists, seen, next_voxel.plus(HORIZONTAL), motion);
    recurse(voxel_map, lists, seen, next_voxel.minus(VERTICAL), motion);
    recurse(voxel_map, lists, seen, next_voxel.plus(VERTICAL), motion);
    recurse(
        voxel_map,
        lists,
        seen,
        next_voxel.minus(HORIZONTAL).minus(VERTICAL),
        motion,
    );
    recurse(
        voxel_map,
        lists,
        seen,
        next_voxel.minus(HORIZONTAL).plus(VERTICAL),
        motion,
    );
    recurse(
        voxel_map,
        lists,
        seen,
        next_voxel.plus(HORIZONTAL).minus(VERTICAL),
        motion,
    );
    recurse(
        voxel_map,
        lists,
        seen,
        next_voxel.plus(HORIZONTAL).plus(VERTICAL),
        motion,
    );
}

fn voxel_hash(position: Vector3D) -> Vector2D {
    let x_div = (position.x / GOOD_VOXEL_SIZE) as i32;
    let y_div = (position.y / GOOD_VOXEL_SIZE) as i32;

    let mut x = GOOD_VOXEL_SIZE * f64::from(x_div);
    let mut y = GOOD_VOXEL_SIZE * f64::from(y_div);

    if position.x < 0.0 {
        x -= GOOD_VOXEL_SIZE;
    }
    if position.y < 0.0 {
        y -= GOOD_VOXEL_SIZE;
    }
    Vector2D { x, y }
}

fn draw_motion_on_voxel_map(
    voxel_map: &mut RedBlackTree<Vector2D, usize>,
    lists: &mut Vec<Vec<Motion>>,
    motion: Motion,
) {
    let mut seen = RedBlackTree::new();
    recurse(
        voxel_map,
        lists,
        &mut seen,
        voxel_hash(motion.pos_one),
        &motion,
    );
}

fn reduce_collision_set(motions: &[Motion]) -> Vec<Vec<Motion>> {
    let mut voxel_map = RedBlackTree::new();
    let mut lists = Vec::new();
    for &motion in motions {
        draw_motion_on_voxel_map(&mut voxel_map, &mut lists, motion);
    }

    let mut result = Vec::new();
    voxel_map.for_each(|_, list| {
        let list = std::mem::take(&mut lists[list]);
        if list.len() > 1 {
            result.push(list);
        }
    });
    result
}

struct CollisionDetector {
    state: RedBlackTree<CallSign, Vector3D>,
}

impl CollisionDetector {
    fn handle_new_frame(&mut self, frame: &[Aircraft]) -> Vec<Collision> {
        let mut motions = Vec::new();
        let mut seen = RedBlackTree::new();

        for aircraft in frame {
            let old_position = self.state.put(aircraft.callsign, aircraft.position);
            let new_position = aircraft.position;
            seen.put(aircraft.callsign, true);
            // Treat newly introduced aircraft as if they were stationary.
            let old_position = old_position.unwrap_or(new_position);
            motions.push(Motion {
                callsign: aircraft.callsign,
                pos_one: old_position,
                pos_two: new_position,
            });
        }

        let mut to_remove = Vec::new();
        self.state.for_each(|key, _| {
            if seen.get(key) != Some(&true) {
                to_remove.push(key);
            }
        });
        for key in to_remove {
            self.state.remove(key);
        }

        let all_reduced = reduce_collision_set(&motions);
        let mut collisions = Vec::new();
        for reduced in &all_reduced {
            for i in 0..reduced.len() {
                let motion1 = &reduced[i];
                for motion2 in &reduced[i + 1..] {
                    if let Some(position) = motion1.find_intersection(motion2) {
                        collisions.push(Collision {
                            aircraft_a: motion1.callsign,
                            aircraft_b: motion2.callsign,
                            position,
                        });
                    }
                }
            }
        }
        collisions
    }
}

struct Simulator {
    aircraft: Vec<CallSign>,
}

impl Simulator {
    fn new(num_aircraft: i32) -> Self {
        Simulator {
            aircraft: (0..num_aircraft).map(CallSign).collect(),
        }
    }

    fn simulate(&self, time: f64) -> Vec<Aircraft> {
        let mut frame = Vec::new();
        for i in (0..self.aircraft.len()).step_by(2) {
            frame.push(Aircraft {
                callsign: self.aircraft[i],
                position: Vector3D {
                    x: time,
                    y: time.cos() * 2.0 + (i as f64) * 3.0,
                    z: 10.0,
                },
            });
            frame.push(Aircraft {
                callsign: self.aircraft[i + 1],
                position: Vector3D {
                    x: time,
                    y: time.sin() * 2.0 + (i as f64) * 3.0,
                    z: 10.0,
                },
            });
        }
        frame
    }
}

fn benchmark(num_aircrafts: i32) -> usize {
    let num_frames = 200;
    let simulator = Simulator::new(num_aircrafts);
    let mut detector = CollisionDetector {
        state: RedBlackTree::new(),
    };
    let mut actual_collisions = 0;
    for i in 0..num_frames {
        let time = f64::from(i) / 10.0;
        let frame = simulator.simulate(time);
        let collisions = detector.handle_new_frame(&frame);
        actual_collisions += collisions.len();
    }
    actual_collisions
}

fn verify_result(actual_collisions: usize, num_aircrafts: i32) -> bool {
    match num_aircrafts {
        1000 | 500 => actual_collisions == 14484,
        250 => actual_collisions == 10830,
        200 => actual_collisions == 8655,
        100 => actual_collisions == 4305,
        10 => actual_collisions == 390,
        2 => actual_collisions == 42,
        _ => false,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    let num_aircrafts = i32::try_from(size).expect("CD: size out of range");
    let collisions = benchmark(num_aircrafts);
    assert!(
        verify_result(collisions, num_aircrafts),
        "CD: no verification result for {num_aircrafts}: {collisions}"
    );
    collisions as u64
}
