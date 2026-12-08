patch jobs base #{{ir_hash}} {
    enum Job {
        Waiting(u32),
        Running(u64),
    }

    fn jobs.init() -> JobState {
        return JobState { current: Job::Running(5u64), idle: Job::Waiting(0u32), count: 0 };
    }

    fn jobs.step(inout s: JobState, dt: f64) -> void {
        match s.current {
            Job::Running(n) => { s.count = cast<i64>(n); },
            Job::Waiting(_) => {},
        }
    }
}
