struct Task {
    id: u64,
}

enum Job {
    Waiting,
    Running(Task),
    Failed(u32),
}

struct JobState {
    current: Job,
    history: [Job; 2],
}

cell jobs {
    state: JobState;
    caps: [];
}

fn jobs.init() -> JobState {
    return JobState { current: Job::Running(Task { id: 5u64 }), history: [Job::Failed(3u32), Job::Waiting] };
}

fn jobs.step(inout s: JobState, dt: f64) -> void {
}
