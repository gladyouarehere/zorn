patch jobs base #{{ir_hash}} {
    enum Job {
        Failed(u32),
        Waiting,
        Running(u64),
    }

    fn jobs.step(inout s: JobState, dt: f64) -> void {
        match s.current {
            Job::Running(n) => { s.count = cast<i64>(n); },
            Job::Failed(code) => { s.count = 0 - cast<i64>(code); },
            Job::Waiting => {},
        }
    }
}
