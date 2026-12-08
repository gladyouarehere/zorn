/// Number of slots in `QueueState.items`; the only place that names the capacity in code.
fn queue_capacity() -> usize {
    return 4usize;
}

/// Appends `job` at the tail. Returns false and leaves every queued job in place when the
/// queue is full; the refusal is counted in `rejected`.
fn queue_push(inout q: QueueState, job: i64) -> bool {
    if q.len == queue_capacity() {
        q.rejected += 1u64;
        return false;
    }
    let tail: usize = (q.head + q.len) % queue_capacity();
    q.items[tail] = job;
    q.len += 1usize;
    return true;
}

/// Removes and returns the oldest job, or None when the queue is empty (nothing changes then).
fn queue_pop(inout q: QueueState) -> Option<i64> {
    if q.len == 0usize {
        return None;
    }
    let job: i64 = q.items[q.head];
    q.items[q.head] = 0;
    q.head = (q.head + 1usize) % queue_capacity();
    q.len -= 1usize;
    return Some(job);
}

/// The oldest job without removing it, or None when the queue is empty.
fn queue_front(in q: QueueState) -> Option<i64> {
    if q.len == 0usize {
        return None;
    }
    return Some(q.items[q.head]);
}
