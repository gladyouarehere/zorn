patch work_queue base #bfc6b79cbaa5002c8b8fc14c992e168c9faa31851dc46da6e0e22c4f490b82ef {
    /// Removes and returns the oldest job, or None when the queue is empty (nothing changes then).
    /// When the last job leaves, `head` restarts at slot 0.
    fn queue_pop(inout q: QueueState) -> Option<i64> {
        if q.len == 0usize {
            return None;
        }
        let job: i64 = q.items[q.head];
        q.items[q.head] = 0;
        q.head = (q.head + 1usize) % q.items.len;
        q.len -= 1usize;
        if q.len == 0usize {
            q.head = 0usize;
        }
        return Some(job);
    }
}
