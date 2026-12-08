//! ticks: 5
//! expect-trap: TRAP_DIV_ZERO in share
//! expect-status: parked
//! expect-state: {"jobs":[{"people":2,"outcome":{"Done":6}},{"people":3,"outcome":{"Done":3}},{"people":0,"outcome":"Pending"},{"people":1,"outcome":"Pending"}],"next":2,"done":2}

// A job processor finishes one job per tick and computes before it records (§10.6 interactive
// recovery). The third job is invalid: the third step traps inside `share` before any write, so
// the cell parks with the earlier results kept, the failing job still pending at `next`, and the
// fourth job untouched. Later ticks do not run (§7.5).

enum Outcome {
    Pending,
    Done(i64),
}

struct Job {
    total: i64,
    people: i64,
    outcome: Outcome,
}

struct State {
    jobs: [Job; 4],
    next: usize,
    done: u32,
}

cell counter {
    state: State;
    caps: [];
}

fn share(j: Job) -> i64 {
    return j.total / j.people;
}

fn counter.init() -> State {
    return State {
        jobs: [
            Job { total: 12, people: 2, outcome: Outcome::Pending },
            Job { total: 9, people: 3, outcome: Outcome::Pending },
            Job { total: 5, people: 0, outcome: Outcome::Pending },
            Job { total: 4, people: 1, outcome: Outcome::Pending },
        ],
        next: 0usize,
        done: 0u32,
    };
}

fn counter.step(inout s: State, _dt: f64) -> void {
    if s.next == 4usize {
        return;
    }
    let result = share(s.jobs[s.next]);
    s.jobs[s.next].outcome = Outcome::Done(result);
    s.next = s.next + 1usize;
    s.done = s.done + 1u32;
}
