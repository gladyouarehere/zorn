/// A capability-free work queue. Clients drive it only through the entries below; `step`
/// does nothing, so queued jobs change only when an entry is called.
cell work_queue {
    state: QueueState;
    caps: [];
    invariant: state.head < state.items.len;
    invariant: state.len <= state.items.len;
}

fn work_queue.init() -> QueueState {
    return QueueState { items: [0; _], head: 0usize, len: 0usize, rejected: 0u64 };
}

fn work_queue.step(inout _s: QueueState, _dt: f64) -> void {}

/// Queues `job` behind every job already queued. Returns true if it was queued, false if the
/// queue was full (the queued jobs are unchanged).
fn work_queue.enqueue(inout s: QueueState, job: i64) -> bool {
    return queue_push(inout s, job);
}

/// Removes and returns the oldest queued job: {"some": job}, or null when the queue is empty.
fn work_queue.dequeue(inout s: QueueState) -> Option<i64> {
    return queue_pop(inout s);
}

/// The job `dequeue` would return next, without removing it.
fn work_queue.peek(in s: QueueState) -> Option<i64> {
    return queue_front(in s);
}

/// Number of queued jobs.
fn work_queue.size(in s: QueueState) -> usize {
    return s.len;
}
