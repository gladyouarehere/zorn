patch work_queue base #{{ir_hash}} {
    /// Capacity 4 -> 8: copies the queued jobs oldest first to slots 0.., so a ring that had
    /// wrapped around stays in FIFO order; the free slots hold 0 and `head` restarts at 0.
    migrate QueueState#{{type_hash:QueueState}} -> QueueState (old) {
        let mut items: [i64; 8] = [0; 8];
        for i in 0usize..old.len {
            items[i] = old.items[(old.head + i) % 4usize];
        }
        return QueueState { items: items, head: 0usize, ..old };
    }
}
