enum Job {
    Waiting,
    Running(u64),
}

struct JobState {
    current: Job,
    idle: Job,
    count: i64,
}

cell jobs {
    state: JobState;
    caps: [];
}

fn jobs.init() -> JobState {
    return JobState { current: Job::Running(5u64), idle: Job::Waiting, count: 0 };
}

fn jobs.step(inout s: JobState, dt: f64) -> void {
    match s.current {
        Job::Running(n) => { s.count = cast<i64>(n); },
        Job::Waiting => {},
    }
}
