//! ticks: 2
//! expect-state: {"ids":[0,1],"jobs":[{"data":{"len":1,"hex":"00"}},{"data":{"len":1,"hex":"01"}}]}

struct Job {
    data: Bytes,
}

struct Queue {
    ids: Seq<usize>,
    jobs: Seq<Job>,
}

cell queue {
    state: Queue;
    caps: [];
}

fn make_job(id: usize) -> Job {
    let mut b = bytes_new();
    bytes_push(inout b, truncate<u8>(id));
    return Job { data: move b };
}

fn queue.init() -> Queue {
    return Queue { ids: seq_new(), jobs: seq_new() };
}

fn queue.step(inout s: Queue, dt: f64) -> void {
    let id = seq_len(in s.ids);
    seq_push(inout s.ids, id);
    seq_push(inout s.jobs, make_job(id));
}

fn queue.take(inout s: Queue, i: usize) -> usize {
    let id = seq_remove(inout s.ids, i);
    let job = seq_remove(inout s.jobs, i);
    assert(bytes_get(in job.data, 0) == truncate<u8>(id));
    return id;
}

fn queue.ordered(in s: Queue) -> bool {
    let mut prev = 0usize;
    for i in 0..seq_len(in s.ids) {
        let id = seq_get(in s.ids, i);
        if bytes_get(in s.jobs[i].data, 0) != truncate<u8>(id) || (i > 0 && id <= prev) {
            return false;
        }
        prev = id;
    }
    return true;
}

fn queue.count(in s: Queue, in other: Seq<Job>) -> usize {
    return seq_len(in other);
}
