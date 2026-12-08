/// One record of a cost-splitting feed: `qty` items at `unit_cents` each, shared by `people`.
struct Job {
    id: u32,
    qty: i64,
    unit_cents: i64,
    people: i64,
}

/// What became of a submitted job. A job leaves `Pending` exactly once.
enum Outcome {
    Pending,
    Done(i64),
    Skipped,
}

struct Slot {
    job: Job,
    outcome: Outcome,
}

/// Jobs in submission order. `slots[0..next]` are finished (done or skipped); `slots[next..len]`
/// wait, and `step` takes `slots[next]` next.
struct Processor {
    slots: [Slot; 16],
    len: usize,
    next: usize,
    done: u32,
    skipped: u32,
    /// `submit` calls refused because all slots were taken.
    rejected: u32,
}

/// A job processor that finishes one job per tick. An invalid record is a domain error: the step
/// traps before it writes anything, so the cell parks with the job still pending at `next`.
cell jobs {
    state: Processor;
    caps: [];
    invariant: state.len <= 16usize;
    invariant: state.next <= state.len;
}

fn jobs.init() -> Processor {
    let empty = Slot {
        job: Job { id: 0u32, qty: 0, unit_cents: 0, people: 0 },
        outcome: Outcome::Pending,
    };
    return Processor {
        slots: [empty; 16],
        len: 0usize,
        next: 0usize,
        done: 0u32,
        skipped: 0u32,
        rejected: 0u32,
    };
}

/// Each person's share in cents. A negative quantity breaks the feed's contract (TRAP_ASSERT);
/// no people to share among is a division by zero (TRAP_DIV_ZERO).
fn share_cents(j: Job) -> i64 {
    assert j.qty >= 0;
    let total = j.qty * j.unit_cents;
    return total / j.people;
}

/// Computes the result first and records it afterwards, so a trap leaves the job pending and
/// every earlier result in place.
fn jobs.step(inout s: Processor, _dt: f64) -> void {
    if s.next == s.len {
        return;
    }
    let share = share_cents(s.slots[s.next].job);
    s.slots[s.next].outcome = Outcome::Done(share);
    s.next = s.next + 1usize;
    s.done = s.done + 1u32;
}

/// Queues `job` behind every submitted job. Returns false, and changes nothing but `rejected`,
/// when all slots are taken.
fn jobs.submit(inout s: Processor, job: Job) -> bool {
    if s.len == 16usize {
        s.rejected = s.rejected + 1u32;
        return false;
    }
    s.slots[s.len] = Slot { job: job, outcome: Outcome::Pending };
    s.len = s.len + 1usize;
    return true;
}

/// Gives up on the job the processor is stuck on. Returns false, and changes nothing, unless the
/// next job to process has this `id`.
fn jobs.skip(inout s: Processor, id: u32) -> bool {
    if s.next == s.len {
        return false;
    }
    if s.slots[s.next].job.id != id {
        return false;
    }
    s.slots[s.next].outcome = Outcome::Skipped;
    s.next = s.next + 1usize;
    s.skipped = s.skipped + 1u32;
    return true;
}
