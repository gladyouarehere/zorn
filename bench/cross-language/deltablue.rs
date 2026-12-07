// DeltaBlue incremental constraint solver derived from Are We Fast Yet?
// (see AWFY-LICENSE.md).

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strength {
    AbsoluteStrongest = -10000,
    Required = -800,
    StrongPreferred = -600,
    Preferred = -400,
    StrongDefault = -200,
    Default = 0,
    WeakDefault = 500,
    AbsoluteWeakest = 10000,
}

impl Strength {
    #[inline]
    fn value(self) -> i32 {
        self as i32
    }
    #[inline]
    fn stronger(self, other: Self) -> bool {
        self.value() < other.value()
    }
    #[inline]
    fn weaker(self, other: Self) -> bool {
        self.value() > other.value()
    }
    #[inline]
    fn weakest(self, other: Self) -> Self {
        if other.weaker(self) { other } else { self }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    None,
    Forward,
    Backward,
}

struct Variable {
    value: i32,
    constraints: Vec<usize>,
    determined_by: Option<usize>,
    mark: i32,
    walk_strength: Strength,
    stay: bool,
}

#[derive(Clone, Copy)]
enum ConstraintKind {
    Stay {
        output: usize,
        satisfied: bool,
    },
    Edit {
        output: usize,
        satisfied: bool,
    },
    Equality {
        v1: usize,
        v2: usize,
        direction: Direction,
    },
    Scale {
        v1: usize,
        v2: usize,
        scale: usize,
        offset: usize,
        direction: Direction,
    },
}

#[derive(Clone, Copy)]
struct Constraint {
    strength: Strength,
    kind: ConstraintKind,
}

struct Planner {
    vars: Vec<Variable>,
    constraints: Vec<Constraint>,
    current_mark: i32,
}

impl Planner {
    fn new() -> Self {
        Self {
            vars: Vec::new(),
            constraints: Vec::new(),
            current_mark: 1,
        }
    }

    fn new_mark(&mut self) -> i32 {
        self.current_mark += 1;
        self.current_mark
    }

    fn new_var(&mut self, value: i32) -> usize {
        let idx = self.vars.len();
        self.vars.push(Variable {
            value,
            constraints: Vec::with_capacity(2),
            determined_by: None,
            mark: 0,
            walk_strength: Strength::AbsoluteWeakest,
            stay: true,
        });
        idx
    }

    fn var_add_constraint(&mut self, v: usize, c: usize) {
        self.vars[v].constraints.push(c);
    }

    fn var_remove_constraint(&mut self, v: usize, c: usize) {
        let var = &mut self.vars[v];
        var.constraints.retain(|&x| x != c);
        if var.determined_by == Some(c) {
            var.determined_by = None;
        }
    }

    fn is_input(&self, c: usize) -> bool {
        matches!(self.constraints[c].kind, ConstraintKind::Edit { .. })
    }

    fn is_satisfied(&self, c: usize) -> bool {
        match self.constraints[c].kind {
            ConstraintKind::Stay { satisfied, .. } | ConstraintKind::Edit { satisfied, .. } => {
                satisfied
            }
            ConstraintKind::Equality { direction, .. }
            | ConstraintKind::Scale { direction, .. } => direction != Direction::None,
        }
    }

    fn add_to_graph(&mut self, c: usize) {
        match self.constraints[c].kind {
            ConstraintKind::Stay { output, .. } => {
                self.var_add_constraint(output, c);
                self.constraints[c].kind = ConstraintKind::Stay {
                    output,
                    satisfied: false,
                };
            }
            ConstraintKind::Edit { output, .. } => {
                self.var_add_constraint(output, c);
                self.constraints[c].kind = ConstraintKind::Edit {
                    output,
                    satisfied: false,
                };
            }
            ConstraintKind::Equality { v1, v2, .. } => {
                self.var_add_constraint(v1, c);
                self.var_add_constraint(v2, c);
                self.constraints[c].kind = ConstraintKind::Equality {
                    v1,
                    v2,
                    direction: Direction::None,
                };
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                ..
            } => {
                self.var_add_constraint(v1, c);
                self.var_add_constraint(v2, c);
                self.var_add_constraint(scale, c);
                self.var_add_constraint(offset, c);
                self.constraints[c].kind = ConstraintKind::Scale {
                    v1,
                    v2,
                    scale,
                    offset,
                    direction: Direction::None,
                };
            }
        }
    }

    fn remove_from_graph(&mut self, c: usize) {
        match self.constraints[c].kind {
            ConstraintKind::Stay { output, .. } => {
                self.var_remove_constraint(output, c);
                self.constraints[c].kind = ConstraintKind::Stay {
                    output,
                    satisfied: false,
                };
            }
            ConstraintKind::Edit { output, .. } => {
                self.var_remove_constraint(output, c);
                self.constraints[c].kind = ConstraintKind::Edit {
                    output,
                    satisfied: false,
                };
            }
            ConstraintKind::Equality { v1, v2, .. } => {
                self.var_remove_constraint(v1, c);
                self.var_remove_constraint(v2, c);
                self.constraints[c].kind = ConstraintKind::Equality {
                    v1,
                    v2,
                    direction: Direction::None,
                };
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                ..
            } => {
                self.var_remove_constraint(v1, c);
                self.var_remove_constraint(v2, c);
                self.var_remove_constraint(scale, c);
                self.var_remove_constraint(offset, c);
                self.constraints[c].kind = ConstraintKind::Scale {
                    v1,
                    v2,
                    scale,
                    offset,
                    direction: Direction::None,
                };
            }
        }
    }

    fn binary_choose_method(
        &self,
        strength: Strength,
        v1: usize,
        v2: usize,
        mark: i32,
    ) -> Direction {
        if self.vars[v1].mark == mark {
            if self.vars[v2].mark != mark && strength.stronger(self.vars[v2].walk_strength) {
                return Direction::Forward;
            }
            return Direction::None;
        }
        if self.vars[v2].mark == mark {
            if self.vars[v1].mark != mark && strength.stronger(self.vars[v1].walk_strength) {
                return Direction::Backward;
            }
            return Direction::None;
        }
        if self.vars[v1]
            .walk_strength
            .weaker(self.vars[v2].walk_strength)
        {
            if strength.stronger(self.vars[v1].walk_strength) {
                return Direction::Backward;
            }
            return Direction::None;
        }
        if strength.stronger(self.vars[v2].walk_strength) {
            return Direction::Forward;
        }
        Direction::None
    }

    fn choose_method(&mut self, c: usize, mark: i32) {
        let strength = self.constraints[c].strength;
        match self.constraints[c].kind {
            ConstraintKind::Stay { output, .. } => {
                let satisfied = self.vars[output].mark != mark
                    && strength.stronger(self.vars[output].walk_strength);
                self.constraints[c].kind = ConstraintKind::Stay { output, satisfied };
            }
            ConstraintKind::Edit { output, .. } => {
                let satisfied = self.vars[output].mark != mark
                    && strength.stronger(self.vars[output].walk_strength);
                self.constraints[c].kind = ConstraintKind::Edit { output, satisfied };
            }
            ConstraintKind::Equality { v1, v2, .. } => {
                let direction = self.binary_choose_method(strength, v1, v2, mark);
                self.constraints[c].kind = ConstraintKind::Equality { v1, v2, direction };
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                ..
            } => {
                let direction = self.binary_choose_method(strength, v1, v2, mark);
                self.constraints[c].kind = ConstraintKind::Scale {
                    v1,
                    v2,
                    scale,
                    offset,
                    direction,
                };
            }
        }
    }

    fn mark_unsatisfied(&mut self, c: usize) {
        match &mut self.constraints[c].kind {
            ConstraintKind::Stay { satisfied, .. } | ConstraintKind::Edit { satisfied, .. } => {
                *satisfied = false;
            }
            ConstraintKind::Equality { direction, .. }
            | ConstraintKind::Scale { direction, .. } => {
                *direction = Direction::None;
            }
        }
    }

    fn get_output(&self, c: usize) -> usize {
        match self.constraints[c].kind {
            ConstraintKind::Stay { output, .. } | ConstraintKind::Edit { output, .. } => output,
            ConstraintKind::Equality { v1, v2, direction }
            | ConstraintKind::Scale {
                v1, v2, direction, ..
            } => {
                if direction == Direction::Forward {
                    v2
                } else {
                    v1
                }
            }
        }
    }

    fn mark_inputs(&mut self, c: usize, mark: i32) {
        match self.constraints[c].kind {
            ConstraintKind::Stay { .. } | ConstraintKind::Edit { .. } => {}
            ConstraintKind::Equality { v1, v2, direction } => {
                let inp = if direction == Direction::Forward {
                    v1
                } else {
                    v2
                };
                self.vars[inp].mark = mark;
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                direction,
            } => {
                let inp = if direction == Direction::Forward {
                    v1
                } else {
                    v2
                };
                self.vars[inp].mark = mark;
                self.vars[scale].mark = mark;
                self.vars[offset].mark = mark;
            }
        }
    }

    fn var_is_known(&self, v: usize, mark: i32) -> bool {
        let var = &self.vars[v];
        var.mark == mark || var.stay || var.determined_by.is_none()
    }

    fn inputs_known(&self, c: usize, mark: i32) -> bool {
        match self.constraints[c].kind {
            ConstraintKind::Stay { .. } | ConstraintKind::Edit { .. } => true,
            ConstraintKind::Equality { v1, v2, direction }
            | ConstraintKind::Scale {
                v1, v2, direction, ..
            } => {
                let inp = if direction == Direction::Forward {
                    v1
                } else {
                    v2
                };
                self.var_is_known(inp, mark)
            }
        }
    }

    fn execute(&mut self, c: usize) {
        match self.constraints[c].kind {
            ConstraintKind::Stay { .. } | ConstraintKind::Edit { .. } => {}
            ConstraintKind::Equality { v1, v2, direction } => {
                if direction == Direction::Forward {
                    self.vars[v2].value = self.vars[v1].value;
                } else {
                    self.vars[v1].value = self.vars[v2].value;
                }
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                direction,
            } => {
                if direction == Direction::Forward {
                    self.vars[v2].value =
                        self.vars[v1].value * self.vars[scale].value + self.vars[offset].value;
                } else {
                    self.vars[v1].value =
                        (self.vars[v2].value - self.vars[offset].value) / self.vars[scale].value;
                }
            }
        }
    }

    fn recalculate(&mut self, c: usize) {
        let strength = self.constraints[c].strength;
        match self.constraints[c].kind {
            ConstraintKind::Stay { output, .. } => {
                self.vars[output].walk_strength = strength;
                self.vars[output].stay = true;
                self.execute(c);
            }
            ConstraintKind::Edit { output, .. } => {
                self.vars[output].walk_strength = strength;
                self.vars[output].stay = false;
            }
            ConstraintKind::Equality { v1, v2, direction } => {
                let (inp, out) = if direction == Direction::Forward {
                    (v1, v2)
                } else {
                    (v2, v1)
                };
                let ws = strength.weakest(self.vars[inp].walk_strength);
                let stay = self.vars[inp].stay;
                self.vars[out].walk_strength = ws;
                self.vars[out].stay = stay;
                if stay {
                    self.execute(c);
                }
            }
            ConstraintKind::Scale {
                v1,
                v2,
                scale,
                offset,
                direction,
            } => {
                let (inp, out) = if direction == Direction::Forward {
                    (v1, v2)
                } else {
                    (v2, v1)
                };
                let ws = strength.weakest(self.vars[inp].walk_strength);
                let stay = self.vars[inp].stay && self.vars[scale].stay && self.vars[offset].stay;
                self.vars[out].walk_strength = ws;
                self.vars[out].stay = stay;
                if stay {
                    self.execute(c);
                }
            }
        }
    }

    fn add_constraints_consuming_to(&self, v: usize, coll: &mut Vec<usize>) {
        let det = self.vars[v].determined_by;
        for &c in &self.vars[v].constraints {
            if Some(c) != det && self.is_satisfied(c) {
                coll.push(c);
            }
        }
    }

    fn add_propagate(&mut self, c: usize, mark: i32) -> bool {
        let mut todo = vec![c];
        let mut head = 0;
        while head < todo.len() {
            let d = todo[head];
            head += 1;
            let out = self.get_output(d);
            if self.vars[out].mark == mark {
                self.incremental_remove(c);
                return false;
            }
            self.recalculate(d);
            self.add_constraints_consuming_to(out, &mut todo);
        }
        true
    }

    fn satisfy(&mut self, c: usize, mark: i32) -> Option<usize> {
        self.choose_method(c, mark);
        if self.is_satisfied(c) {
            self.mark_inputs(c, mark);
            let out = self.get_output(c);
            let overridden = self.vars[out].determined_by;
            if let Some(ov) = overridden {
                self.mark_unsatisfied(ov);
            }
            self.vars[out].determined_by = Some(c);
            assert!(self.add_propagate(c, mark), "Cycle encountered");
            self.vars[out].mark = mark;
            overridden
        } else {
            assert!(
                self.constraints[c].strength != Strength::Required,
                "Could not satisfy a required constraint"
            );
            None
        }
    }

    fn incremental_add(&mut self, c: usize) {
        let mark = self.new_mark();
        let mut overridden = self.satisfy(c, mark);
        while let Some(ov) = overridden {
            overridden = self.satisfy(ov, mark);
        }
    }

    fn remove_propagate_from(&mut self, out: usize) -> Vec<usize> {
        let mut unsatisfied = Vec::new();
        self.vars[out].determined_by = None;
        self.vars[out].walk_strength = Strength::AbsoluteWeakest;
        self.vars[out].stay = true;

        let mut todo = vec![out];
        let mut head = 0;
        while head < todo.len() {
            let v = todo[head];
            head += 1;

            let det = self.vars[v].determined_by;
            let len = self.vars[v].constraints.len();
            for i in 0..len {
                let c = self.vars[v].constraints[i];
                if !self.is_satisfied(c) {
                    unsatisfied.push(c);
                }
            }
            for i in 0..len {
                let c = self.vars[v].constraints[i];
                if Some(c) != det && self.is_satisfied(c) {
                    self.recalculate(c);
                    let cout = self.get_output(c);
                    todo.push(cout);
                }
            }
        }
        unsatisfied.sort_by_key(|&c| self.constraints[c].strength.value());
        unsatisfied
    }

    fn incremental_remove(&mut self, c: usize) {
        let out = self.get_output(c);
        self.mark_unsatisfied(c);
        self.remove_from_graph(c);

        let unsatisfied = self.remove_propagate_from(out);
        for u in unsatisfied {
            self.incremental_add(u);
        }
    }

    fn add_constraint(&mut self, kind: ConstraintKind, strength: Strength) -> usize {
        let c = self.constraints.len();
        self.constraints.push(Constraint { strength, kind });
        self.add_to_graph(c);
        self.incremental_add(c);
        c
    }

    fn destroy_constraint(&mut self, c: usize) {
        if self.is_satisfied(c) {
            self.incremental_remove(c);
        }
        self.remove_from_graph(c);
    }

    fn make_plan(&mut self, mut todo: Vec<usize>) -> Vec<usize> {
        let mark = self.new_mark();
        let mut plan = Vec::with_capacity(15);
        let mut head = 0;
        while head < todo.len() {
            let c = todo[head];
            head += 1;
            let out = self.get_output(c);
            if self.vars[out].mark != mark && self.inputs_known(c, mark) {
                plan.push(c);
                self.vars[out].mark = mark;
                self.add_constraints_consuming_to(out, &mut todo);
            }
        }
        plan
    }

    fn extract_plan_from_constraints(&mut self, constraints: &[usize]) -> Vec<usize> {
        let mut sources = Vec::new();
        for &c in constraints {
            if self.is_input(c) && self.is_satisfied(c) {
                sources.push(c);
            }
        }
        self.make_plan(sources)
    }

    fn execute_plan(&mut self, plan: &[usize]) {
        for &c in plan {
            self.execute(c);
        }
    }

    fn change(&mut self, var: usize, new_value: i32) {
        let edit_c = self.add_constraint(
            ConstraintKind::Edit {
                output: var,
                satisfied: false,
            },
            Strength::Preferred,
        );
        let plan = self.extract_plan_from_constraints(&[edit_c]);
        for _ in 0..10 {
            self.vars[var].value = new_value;
            self.execute_plan(&plan);
        }
        self.destroy_constraint(edit_c);
    }
}

fn chain_test(n: usize) -> u64 {
    let mut planner = Planner::new();
    let mut vars = Vec::with_capacity(n + 1);
    for _ in 0..=n {
        vars.push(planner.new_var(0));
    }
    for i in 0..n {
        planner.add_constraint(
            ConstraintKind::Equality {
                v1: vars[i],
                v2: vars[i + 1],
                direction: Direction::None,
            },
            Strength::Required,
        );
    }
    planner.add_constraint(
        ConstraintKind::Stay {
            output: vars[n],
            satisfied: false,
        },
        Strength::StrongDefault,
    );
    let edit_c = planner.add_constraint(
        ConstraintKind::Edit {
            output: vars[0],
            satisfied: false,
        },
        Strength::Preferred,
    );
    let plan = planner.extract_plan_from_constraints(&[edit_c]);
    let mut sum = 0u64;
    for i in 0..100i32 {
        planner.vars[vars[0]].value = i;
        planner.execute_plan(&plan);
        let actual = planner.vars[vars[n]].value;
        assert_eq!(actual, i, "Chain test failed!");
        sum += actual as u64;
    }
    let plan_len = plan.len() as u64;
    planner.destroy_constraint(edit_c);
    sum + plan_len
}

fn projection_test(n: usize) -> u64 {
    let mut planner = Planner::new();
    let mut dests = Vec::with_capacity(n);
    let scale = planner.new_var(10);
    let offset = planner.new_var(1000);
    let mut src = 0usize;
    let mut dst = 0usize;
    for i in 1..=n {
        src = planner.new_var(i as i32);
        dst = planner.new_var(i as i32);
        dests.push(dst);
        planner.add_constraint(
            ConstraintKind::Stay {
                output: src,
                satisfied: false,
            },
            Strength::Default,
        );
        planner.add_constraint(
            ConstraintKind::Scale {
                v1: src,
                v2: dst,
                scale,
                offset,
                direction: Direction::None,
            },
            Strength::Required,
        );
    }

    let mut sum = 0u64;
    planner.change(src, 17);
    let v1 = planner.vars[dst].value;
    assert_eq!(v1, 1170, "Projection test 1 failed!");
    sum += v1 as u64;

    planner.change(dst, 1050);
    let v2 = planner.vars[src].value;
    assert_eq!(v2, 5, "Projection test 2 failed!");
    sum += v2 as u64;

    planner.change(scale, 5);
    for (i, &d) in dests[..n - 1].iter().enumerate() {
        let actual = planner.vars[d].value;
        assert_eq!(actual, (i as i32 + 1) * 5 + 1000, "Projection test 3 failed!");
        sum += actual as u64;
    }

    planner.change(offset, 2000);
    for (i, &d) in dests[..n - 1].iter().enumerate() {
        let actual = planner.vars[d].value;
        assert_eq!(actual, (i as i32 + 1) * 5 + 2000, "Projection test 4 failed!");
        sum += actual as u64;
    }
    sum
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    assert!(size > 0);
    let n = size as usize;
    let chain = chain_test(n);
    let proj = projection_test(n);
    (chain << 32) | proj
}
