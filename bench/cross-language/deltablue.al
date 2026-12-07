// DeltaBlue incremental constraint solver, derived from Are We Fast Yet?
// (see AWFY-LICENSE.md).
// Variables and constraints live in typed arenas linked by generational handles;
// constraint polymorphism uses an exhaustive payload enum, and variable
// constraint lists, worklists, and plans use Seq<T>.

enum Strength {
    AbsoluteStrongest,
    Required,
    StrongPreferred,
    Preferred,
    StrongDefault,
    Default,
    WeakDefault,
    AbsoluteWeakest,
}

enum Direction {
    Unsatisfied,
    Forward,
    Backward,
}

struct Variable {
    value: i32,
    constraints: usize,
    determined_by: Option<Handle<Constraint>>,
    mark: i32,
    walk_strength: Strength,
    stay: bool,
}

struct UnaryData {
    output: Handle<Variable>,
    satisfied: bool,
}

struct EqualityData {
    v1: Handle<Variable>,
    v2: Handle<Variable>,
    direction: Direction,
}

struct ScaleData {
    v1: Handle<Variable>,
    v2: Handle<Variable>,
    scale: Handle<Variable>,
    offset: Handle<Variable>,
    direction: Direction,
}

enum ConstraintKind {
    Stay(UnaryData),
    Edit(UnaryData),
    Equality(EqualityData),
    Scale(ScaleData),
}

struct Constraint {
    strength: Strength,
    kind: ConstraintKind,
}

struct Planner {
    vars: Arena<Variable>,
    var_constraints: Seq<Seq<Handle<Constraint>>>,
    constraints: Arena<Constraint>,
    current_mark: i32,
}

struct State {
    checksum: u64,
    size: u32,
}

cell deltablue {
    state: State;
    caps: [];
}

fn deltablue.init() -> State {
    return State { checksum: 0, size: 100 };
}

fn strength_value(s: Strength) -> i32 {
    match s {
        Strength::AbsoluteStrongest => { return -10000i32; }
        Strength::Required => { return -800i32; }
        Strength::StrongPreferred => { return -600i32; }
        Strength::Preferred => { return -400i32; }
        Strength::StrongDefault => { return -200i32; }
        Strength::Default => { return 0i32; }
        Strength::WeakDefault => { return 500i32; }
        Strength::AbsoluteWeakest => { return 10000i32; }
    }
}

fn strength_same(a: Strength, b: Strength) -> bool {
    return strength_value(a) == strength_value(b);
}

fn strength_stronger(a: Strength, b: Strength) -> bool {
    return strength_value(a) < strength_value(b);
}

fn strength_weaker(a: Strength, b: Strength) -> bool {
    return strength_value(a) > strength_value(b);
}

fn strength_weakest(a: Strength, b: Strength) -> Strength {
    if strength_weaker(b, a) {
        return b;
    }
    return a;
}

fn planner_new() -> Planner {
    return Planner {
        vars: arena_new(),
        var_constraints: seq_new(),
        constraints: arena_new(),
        current_mark: 1i32,
    };
}

fn new_mark(inout p: Planner) -> i32 {
    p.current_mark += 1i32;
    return p.current_mark;
}

fn var_new(inout p: Planner, value: i32) -> Handle<Variable> {
    let idx = seq_len(in p.var_constraints);
    let list: Seq<Handle<Constraint>> = seq_new();
    seq_push(inout p.var_constraints, move list);
    return arena_alloc(inout p.vars, Variable {
        value: value,
        constraints: idx,
        determined_by: None,
        mark: 0i32,
        walk_strength: Strength::AbsoluteWeakest,
        stay: true,
    });
}

fn var_add_constraint(inout p: Planner, v: Handle<Variable>, c: Handle<Constraint>) -> void {
    let idx = p.vars[v].constraints;
    seq_push(inout p.var_constraints[idx], c);
}

fn var_remove_constraint(inout p: Planner, v: Handle<Variable>, c: Handle<Constraint>) -> void {
    let idx = p.vars[v].constraints;
    let mut i: usize = 0;
    let mut len = seq_len(in p.var_constraints[idx]);
    while i < len {
        if p.var_constraints[idx][i] == c {
            let _removed = seq_remove(inout p.var_constraints[idx], i);
            len -= 1;
        } else {
            i += 1;
        }
    }
    match p.vars[v].determined_by {
        Some(det) => {
            if det == c {
                p.vars[v].determined_by = None;
            }
        }
        None => {}
    }
}

fn constraint_is_input(in p: Planner, c: Handle<Constraint>) -> bool {
    match p.constraints[c].kind {
        ConstraintKind::Edit(_) => { return true; }
        ConstraintKind::Stay(_) => { return false; }
        ConstraintKind::Equality(_) => { return false; }
        ConstraintKind::Scale(_) => { return false; }
    }
}

fn constraint_is_satisfied(in p: Planner, c: Handle<Constraint>) -> bool {
    match p.constraints[c].kind {
        ConstraintKind::Stay(u) => { return u.satisfied; }
        ConstraintKind::Edit(u) => { return u.satisfied; }
        ConstraintKind::Equality(e) => { return e.direction != Direction::Unsatisfied; }
        ConstraintKind::Scale(sc) => { return sc.direction != Direction::Unsatisfied; }
    }
}

fn constraint_add_to_graph(inout p: Planner, c: Handle<Constraint>) -> void {
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(u) => {
            var_add_constraint(inout p, u.output, c);
            p.constraints[c].kind = ConstraintKind::Stay(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Edit(u) => {
            var_add_constraint(inout p, u.output, c);
            p.constraints[c].kind = ConstraintKind::Edit(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Equality(e) => {
            var_add_constraint(inout p, e.v1, c);
            var_add_constraint(inout p, e.v2, c);
            p.constraints[c].kind = ConstraintKind::Equality(EqualityData {
                v1: e.v1,
                v2: e.v2,
                direction: Direction::Unsatisfied,
            });
        }
        ConstraintKind::Scale(sc) => {
            var_add_constraint(inout p, sc.v1, c);
            var_add_constraint(inout p, sc.v2, c);
            var_add_constraint(inout p, sc.scale, c);
            var_add_constraint(inout p, sc.offset, c);
            p.constraints[c].kind = ConstraintKind::Scale(ScaleData {
                v1: sc.v1,
                v2: sc.v2,
                scale: sc.scale,
                offset: sc.offset,
                direction: Direction::Unsatisfied,
            });
        }
    }
}

fn constraint_remove_from_graph(inout p: Planner, c: Handle<Constraint>) -> void {
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(u) => {
            var_remove_constraint(inout p, u.output, c);
            p.constraints[c].kind = ConstraintKind::Stay(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Edit(u) => {
            var_remove_constraint(inout p, u.output, c);
            p.constraints[c].kind = ConstraintKind::Edit(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Equality(e) => {
            var_remove_constraint(inout p, e.v1, c);
            var_remove_constraint(inout p, e.v2, c);
            p.constraints[c].kind = ConstraintKind::Equality(EqualityData {
                v1: e.v1,
                v2: e.v2,
                direction: Direction::Unsatisfied,
            });
        }
        ConstraintKind::Scale(sc) => {
            var_remove_constraint(inout p, sc.v1, c);
            var_remove_constraint(inout p, sc.v2, c);
            var_remove_constraint(inout p, sc.scale, c);
            var_remove_constraint(inout p, sc.offset, c);
            p.constraints[c].kind = ConstraintKind::Scale(ScaleData {
                v1: sc.v1,
                v2: sc.v2,
                scale: sc.scale,
                offset: sc.offset,
                direction: Direction::Unsatisfied,
            });
        }
    }
}

fn binary_choose_method(
    in p: Planner,
    strength: Strength,
    v1: Handle<Variable>,
    v2: Handle<Variable>,
    mark: i32,
) -> Direction {
    if p.vars[v1].mark == mark {
        if p.vars[v2].mark != mark && strength_stronger(strength, p.vars[v2].walk_strength) {
            return Direction::Forward;
        }
        return Direction::Unsatisfied;
    }
    if p.vars[v2].mark == mark {
        if p.vars[v1].mark != mark && strength_stronger(strength, p.vars[v1].walk_strength) {
            return Direction::Backward;
        }
        return Direction::Unsatisfied;
    }
    if strength_weaker(p.vars[v1].walk_strength, p.vars[v2].walk_strength) {
        if strength_stronger(strength, p.vars[v1].walk_strength) {
            return Direction::Backward;
        }
        return Direction::Unsatisfied;
    }
    if strength_stronger(strength, p.vars[v2].walk_strength) {
        return Direction::Forward;
    }
    return Direction::Unsatisfied;
}

fn constraint_choose_method(inout p: Planner, c: Handle<Constraint>, mark: i32) -> void {
    let strength = p.constraints[c].strength;
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(u) => {
            let sat = p.vars[u.output].mark != mark && strength_stronger(strength, p.vars[u.output].walk_strength);
            p.constraints[c].kind = ConstraintKind::Stay(UnaryData {
                output: u.output,
                satisfied: sat,
            });
        }
        ConstraintKind::Edit(u) => {
            let sat = p.vars[u.output].mark != mark && strength_stronger(strength, p.vars[u.output].walk_strength);
            p.constraints[c].kind = ConstraintKind::Edit(UnaryData {
                output: u.output,
                satisfied: sat,
            });
        }
        ConstraintKind::Equality(e) => {
            let dir = binary_choose_method(in p, strength, e.v1, e.v2, mark);
            p.constraints[c].kind = ConstraintKind::Equality(EqualityData {
                v1: e.v1,
                v2: e.v2,
                direction: dir,
            });
        }
        ConstraintKind::Scale(sc) => {
            let dir = binary_choose_method(in p, strength, sc.v1, sc.v2, mark);
            p.constraints[c].kind = ConstraintKind::Scale(ScaleData {
                v1: sc.v1,
                v2: sc.v2,
                scale: sc.scale,
                offset: sc.offset,
                direction: dir,
            });
        }
    }
}

fn constraint_mark_unsatisfied(inout p: Planner, c: Handle<Constraint>) -> void {
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(u) => {
            p.constraints[c].kind = ConstraintKind::Stay(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Edit(u) => {
            p.constraints[c].kind = ConstraintKind::Edit(UnaryData {
                output: u.output,
                satisfied: false,
            });
        }
        ConstraintKind::Equality(e) => {
            p.constraints[c].kind = ConstraintKind::Equality(EqualityData {
                v1: e.v1,
                v2: e.v2,
                direction: Direction::Unsatisfied,
            });
        }
        ConstraintKind::Scale(sc) => {
            p.constraints[c].kind = ConstraintKind::Scale(ScaleData {
                v1: sc.v1,
                v2: sc.v2,
                scale: sc.scale,
                offset: sc.offset,
                direction: Direction::Unsatisfied,
            });
        }
    }
}

fn constraint_get_output(in p: Planner, c: Handle<Constraint>) -> Handle<Variable> {
    match p.constraints[c].kind {
        ConstraintKind::Stay(u) => { return u.output; }
        ConstraintKind::Edit(u) => { return u.output; }
        ConstraintKind::Equality(e) => {
            if e.direction == Direction::Forward {
                return e.v2;
            }
            return e.v1;
        }
        ConstraintKind::Scale(sc) => {
            if sc.direction == Direction::Forward {
                return sc.v2;
            }
            return sc.v1;
        }
    }
}

fn constraint_mark_inputs(inout p: Planner, c: Handle<Constraint>, mark: i32) -> void {
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(_) => {}
        ConstraintKind::Edit(_) => {}
        ConstraintKind::Equality(e) => {
            if e.direction == Direction::Forward {
                p.vars[e.v1].mark = mark;
            } else {
                p.vars[e.v2].mark = mark;
            }
        }
        ConstraintKind::Scale(sc) => {
            if sc.direction == Direction::Forward {
                p.vars[sc.v1].mark = mark;
            } else {
                p.vars[sc.v2].mark = mark;
            }
            p.vars[sc.scale].mark = mark;
            p.vars[sc.offset].mark = mark;
        }
    }
}

fn var_is_known(in p: Planner, v: Handle<Variable>, mark: i32) -> bool {
    return p.vars[v].mark == mark || p.vars[v].stay || is_none(p.vars[v].determined_by);
}

fn constraint_inputs_known(in p: Planner, c: Handle<Constraint>, mark: i32) -> bool {
    match p.constraints[c].kind {
        ConstraintKind::Stay(_) => { return true; }
        ConstraintKind::Edit(_) => { return true; }
        ConstraintKind::Equality(e) => {
            if e.direction == Direction::Forward {
                return var_is_known(in p, e.v1, mark);
            }
            return var_is_known(in p, e.v2, mark);
        }
        ConstraintKind::Scale(sc) => {
            if sc.direction == Direction::Forward {
                return var_is_known(in p, sc.v1, mark);
            }
            return var_is_known(in p, sc.v2, mark);
        }
    }
}

fn constraint_execute(inout p: Planner, c: Handle<Constraint>) -> void {
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(_) => {}
        ConstraintKind::Edit(_) => {}
        ConstraintKind::Equality(e) => {
            if e.direction == Direction::Forward {
                p.vars[e.v2].value = p.vars[e.v1].value;
            } else {
                p.vars[e.v1].value = p.vars[e.v2].value;
            }
        }
        ConstraintKind::Scale(sc) => {
            if sc.direction == Direction::Forward {
                p.vars[sc.v2].value = p.vars[sc.v1].value * p.vars[sc.scale].value + p.vars[sc.offset].value;
            } else {
                p.vars[sc.v1].value = (p.vars[sc.v2].value - p.vars[sc.offset].value) / p.vars[sc.scale].value;
            }
        }
    }
}

fn constraint_recalculate(inout p: Planner, c: Handle<Constraint>) -> void {
    let strength = p.constraints[c].strength;
    let kind = p.constraints[c].kind;
    match kind {
        ConstraintKind::Stay(u) => {
            p.vars[u.output].walk_strength = strength;
            p.vars[u.output].stay = true;
            constraint_execute(inout p, c);
        }
        ConstraintKind::Edit(u) => {
            p.vars[u.output].walk_strength = strength;
            p.vars[u.output].stay = false;
        }
        ConstraintKind::Equality(e) => {
            let mut inp = e.v2;
            let mut out = e.v1;
            if e.direction == Direction::Forward {
                inp = e.v1;
                out = e.v2;
            }
            p.vars[out].walk_strength = strength_weakest(strength, p.vars[inp].walk_strength);
            p.vars[out].stay = p.vars[inp].stay;
            if p.vars[out].stay {
                constraint_execute(inout p, c);
            }
        }
        ConstraintKind::Scale(sc) => {
            let mut inp = sc.v2;
            let mut out = sc.v1;
            if sc.direction == Direction::Forward {
                inp = sc.v1;
                out = sc.v2;
            }
            p.vars[out].walk_strength = strength_weakest(strength, p.vars[inp].walk_strength);
            p.vars[out].stay = p.vars[inp].stay && p.vars[sc.scale].stay && p.vars[sc.offset].stay;
            if p.vars[out].stay {
                constraint_execute(inout p, c);
            }
        }
    }
}

fn add_constraints_consuming_to(
    in p: Planner,
    v: Handle<Variable>,
    inout coll: Seq<Handle<Constraint>>,
) -> void {
    let det = p.vars[v].determined_by;
    let idx = p.vars[v].constraints;
    let len = seq_len(in p.var_constraints[idx]);
    for i in 0usize..len {
        let c = p.var_constraints[idx][i];
        let mut is_det = false;
        match det {
            Some(d) => { is_det = d == c; }
            None => {}
        }
        if !is_det && constraint_is_satisfied(in p, c) {
            seq_push(inout coll, c);
        }
    }
}

fn sort_constraints_by_strength(in p: Planner, inout list: Seq<Handle<Constraint>>) -> void {
    let n = seq_len(in list);
    if n <= 1 {
        return;
    }
    // Heapsort by strength (strongest first => ascending strength_value).
    // Build max-heap where larger strength_value (weaker) is at the root.
    let mut start = n / 2;
    while start > 0 {
        start -= 1;
        let mut root = start;
        let mut sifting = true;
        while sifting {
            let left = root * 2 + 1;
            if left >= n {
                sifting = false;
            } else {
                let mut swap_idx = root;
                if strength_value(p.constraints[list[swap_idx]].strength) < strength_value(p.constraints[list[left]].strength) {
                    swap_idx = left;
                }
                let right = left + 1;
                if right < n && strength_value(p.constraints[list[swap_idx]].strength) < strength_value(p.constraints[list[right]].strength) {
                    swap_idx = right;
                }
                if swap_idx == root {
                    sifting = false;
                } else {
                    let tmp = list[root];
                    list[root] = list[swap_idx];
                    list[swap_idx] = tmp;
                    root = swap_idx;
                }
            }
        }
    }
    let mut end = n - 1;
    while end > 0 {
        let tmp = list[end];
        list[end] = list[0];
        list[0] = tmp;
        let mut root: usize = 0;
        let mut sifting = true;
        while sifting {
            let left = root * 2 + 1;
            if left >= end {
                sifting = false;
            } else {
                let mut swap_idx = root;
                if strength_value(p.constraints[list[swap_idx]].strength) < strength_value(p.constraints[list[left]].strength) {
                    swap_idx = left;
                }
                let right = left + 1;
                if right < end && strength_value(p.constraints[list[swap_idx]].strength) < strength_value(p.constraints[list[right]].strength) {
                    swap_idx = right;
                }
                if swap_idx == root {
                    sifting = false;
                } else {
                    let t2 = list[root];
                    list[root] = list[swap_idx];
                    list[swap_idx] = t2;
                    root = swap_idx;
                }
            }
        }
        end -= 1;
    }
}

fn remove_propagate_from(inout p: Planner, out: Handle<Variable>) -> Seq<Handle<Constraint>> {
    let mut unsatisfied: Seq<Handle<Constraint>> = seq_new();
    p.vars[out].determined_by = None;
    p.vars[out].walk_strength = Strength::AbsoluteWeakest;
    p.vars[out].stay = true;

    let mut todo: Seq<Handle<Variable>> = seq_new();
    seq_push(inout todo, out);
    let mut head: usize = 0;

    while head < seq_len(in todo) {
        let v = todo[head];
        head += 1;

        let idx = p.vars[v].constraints;
        let len = seq_len(in p.var_constraints[idx]);
        for i in 0usize..len {
            let c = p.var_constraints[idx][i];
            if !constraint_is_satisfied(in p, c) {
                seq_push(inout unsatisfied, c);
            }
        }

        let det = p.vars[v].determined_by;
        for i in 0usize..len {
            let c = p.var_constraints[idx][i];
            let mut is_det = false;
            match det {
                Some(d) => { is_det = d == c; }
                None => {}
            }
            if !is_det && constraint_is_satisfied(in p, c) {
                constraint_recalculate(inout p, c);
                let cout = constraint_get_output(in p, c);
                seq_push(inout todo, cout);
            }
        }
    }

    sort_constraints_by_strength(in p, inout unsatisfied);
    return move unsatisfied;
}

fn add_propagate(inout p: Planner, c: Handle<Constraint>, mark: i32) -> bool {
    let mut todo: Seq<Handle<Constraint>> = seq_new();
    seq_push(inout todo, c);
    let mut head: usize = 0;

    while head < seq_len(in todo) {
        let d = todo[head];
        head += 1;
        let out = constraint_get_output(in p, d);
        if p.vars[out].mark == mark {
            incremental_remove(inout p, c);
            return false;
        }
        constraint_recalculate(inout p, d);
        add_constraints_consuming_to(in p, out, inout todo);
    }
    return true;
}

fn satisfy(inout p: Planner, c: Handle<Constraint>, mark: i32) -> Option<Handle<Constraint>> {
    constraint_choose_method(inout p, c, mark);
    if constraint_is_satisfied(in p, c) {
        constraint_mark_inputs(inout p, c, mark);
        let out = constraint_get_output(in p, c);
        let overridden = p.vars[out].determined_by;
        match overridden {
            Some(ov) => { constraint_mark_unsatisfied(inout p, ov); }
            None => {}
        }
        p.vars[out].determined_by = Some(c);
        assert add_propagate(inout p, c, mark);
        p.vars[out].mark = mark;
        return overridden;
    }
    assert !strength_same(p.constraints[c].strength, Strength::Required);
    return None;
}

fn incremental_add(inout p: Planner, c: Handle<Constraint>) -> void {
    let mark = new_mark(inout p);
    let mut overridden = satisfy(inout p, c, mark);
    while is_some(overridden) {
        let next = unwrap(overridden);
        overridden = satisfy(inout p, next, mark);
    }
}

fn incremental_remove(inout p: Planner, c: Handle<Constraint>) -> void {
    let out = constraint_get_output(in p, c);
    constraint_mark_unsatisfied(inout p, c);
    constraint_remove_from_graph(inout p, c);

    let unsatisfied = remove_propagate_from(inout p, out);
    let len = seq_len(in unsatisfied);
    for i in 0usize..len {
        incremental_add(inout p, unsatisfied[i]);
    }
}

fn add_constraint(inout p: Planner, c: Handle<Constraint>) -> void {
    constraint_add_to_graph(inout p, c);
    incremental_add(inout p, c);
}

fn destroy_constraint(inout p: Planner, c: Handle<Constraint>) -> void {
    if constraint_is_satisfied(in p, c) {
        incremental_remove(inout p, c);
    }
    constraint_remove_from_graph(inout p, c);
    let _freed = arena_free(inout p.constraints, c);
}

fn make_stay(inout p: Planner, v: Handle<Variable>, strength: Strength) -> Handle<Constraint> {
    let c = arena_alloc(inout p.constraints, Constraint {
        strength: strength,
        kind: ConstraintKind::Stay(UnaryData { output: v, satisfied: false }),
    });
    add_constraint(inout p, c);
    return c;
}

fn make_edit(inout p: Planner, v: Handle<Variable>, strength: Strength) -> Handle<Constraint> {
    let c = arena_alloc(inout p.constraints, Constraint {
        strength: strength,
        kind: ConstraintKind::Edit(UnaryData { output: v, satisfied: false }),
    });
    add_constraint(inout p, c);
    return c;
}

fn make_equality(
    inout p: Planner,
    v1: Handle<Variable>,
    v2: Handle<Variable>,
    strength: Strength,
) -> Handle<Constraint> {
    let c = arena_alloc(inout p.constraints, Constraint {
        strength: strength,
        kind: ConstraintKind::Equality(EqualityData {
            v1: v1,
            v2: v2,
            direction: Direction::Unsatisfied,
        }),
    });
    add_constraint(inout p, c);
    return c;
}

fn make_scale(
    inout p: Planner,
    src: Handle<Variable>,
    scale: Handle<Variable>,
    offset: Handle<Variable>,
    dest: Handle<Variable>,
    strength: Strength,
) -> Handle<Constraint> {
    let c = arena_alloc(inout p.constraints, Constraint {
        strength: strength,
        kind: ConstraintKind::Scale(ScaleData {
            v1: src,
            v2: dest,
            scale: scale,
            offset: offset,
            direction: Direction::Unsatisfied,
        }),
    });
    add_constraint(inout p, c);
    return c;
}

fn make_plan(inout p: Planner, move sources: Seq<Handle<Constraint>>) -> Seq<Handle<Constraint>> {
    let mark = new_mark(inout p);
    let mut plan: Seq<Handle<Constraint>> = seq_new();
    let mut todo = move sources;
    let mut head: usize = 0;

    while head < seq_len(in todo) {
        let c = todo[head];
        head += 1;
        let out = constraint_get_output(in p, c);
        if p.vars[out].mark != mark && constraint_inputs_known(in p, c, mark) {
            seq_push(inout plan, c);
            p.vars[out].mark = mark;
            add_constraints_consuming_to(in p, out, inout todo);
        }
    }
    return move plan;
}

fn extract_plan_from_constraints(
    inout p: Planner,
    in constraints: Seq<Handle<Constraint>>,
) -> Seq<Handle<Constraint>> {
    let mut sources: Seq<Handle<Constraint>> = seq_new();
    let len = seq_len(in constraints);
    for i in 0usize..len {
        let c = constraints[i];
        if constraint_is_input(in p, c) && constraint_is_satisfied(in p, c) {
            seq_push(inout sources, c);
        }
    }
    return make_plan(inout p, move sources);
}

fn execute_plan(inout p: Planner, in plan: Seq<Handle<Constraint>>) -> void {
    let len = seq_len(in plan);
    for i in 0usize..len {
        constraint_execute(inout p, plan[i]);
    }
}

fn planner_change(inout p: Planner, v: Handle<Variable>, new_value: i32) -> void {
    let edit_c = make_edit(inout p, v, Strength::Preferred);
    let mut edit_v: Seq<Handle<Constraint>> = seq_new();
    seq_push(inout edit_v, edit_c);
    let plan = extract_plan_from_constraints(inout p, in edit_v);
    for _i in 0usize..10usize {
        p.vars[v].value = new_value;
        execute_plan(inout p, in plan);
    }
    destroy_constraint(inout p, edit_c);
}

fn chain_test(n: usize) -> u64 {
    let mut p = planner_new();
    let mut vars: Seq<Handle<Variable>> = seq_new();
    for _i in 0usize..(n + 1) {
        let v = var_new(inout p, 0i32);
        seq_push(inout vars, v);
    }
    for i in 0usize..n {
        let _eq = make_equality(inout p, vars[i], vars[i + 1], Strength::Required);
    }
    let _stay = make_stay(inout p, vars[n], Strength::StrongDefault);
    let edit_c = make_edit(inout p, vars[0], Strength::Preferred);
    let mut edit_v: Seq<Handle<Constraint>> = seq_new();
    seq_push(inout edit_v, edit_c);
    let plan = extract_plan_from_constraints(inout p, in edit_v);

    let mut sum: u64 = 0;
    for i in 0i32..100i32 {
        p.vars[vars[0]].value = i;
        execute_plan(inout p, in plan);
        let actual = p.vars[vars[n]].value;
        assert actual == i;
        sum += cast<u64>(actual);
    }
    let plan_len = cast<u64>(seq_len(in plan));
    destroy_constraint(inout p, edit_c);
    return sum + plan_len;
}

fn projection_test(n: usize) -> u64 {
    let mut p = planner_new();
    let mut dests: Seq<Handle<Variable>> = seq_new();
    let scale = var_new(inout p, 10i32);
    let offset = var_new(inout p, 1000i32);

    let mut src = scale;
    let mut dst = offset;
    for i in 1usize..(n + 1) {
        let val = cast<i32>(i);
        src = var_new(inout p, val);
        dst = var_new(inout p, val);
        seq_push(inout dests, dst);
        let _stay = make_stay(inout p, src, Strength::Default);
        let _scale = make_scale(inout p, src, scale, offset, dst, Strength::Required);
    }

    let mut sum: u64 = 0;
    planner_change(inout p, src, 17i32);
    let v1 = p.vars[dst].value;
    assert v1 == 1170i32;
    sum += cast<u64>(v1);

    planner_change(inout p, dst, 1050i32);
    let v2 = p.vars[src].value;
    assert v2 == 5i32;
    sum += cast<u64>(v2);

    planner_change(inout p, scale, 5i32);
    for i in 0usize..(n - 1) {
        let actual = p.vars[dests[i]].value;
        let expected = (cast<i32>(i) + 1i32) * 5i32 + 1000i32;
        assert actual == expected;
        sum += cast<u64>(actual);
    }

    planner_change(inout p, offset, 2000i32);
    for i in 0usize..(n - 1) {
        let actual = p.vars[dests[i]].value;
        let expected = (cast<i32>(i) + 1i32) * 5i32 + 2000i32;
        assert actual == expected;
        sum += cast<u64>(actual);
    }
    return sum;
}

fn deltablue.step(inout state: State, dt: f64) -> void {
    assert state.size > 0;
    let n = cast<usize>(state.size);
    let chain = chain_test(n);
    let proj = projection_test(n);
    state.checksum = chain * 4294967296u64 + proj;
}
