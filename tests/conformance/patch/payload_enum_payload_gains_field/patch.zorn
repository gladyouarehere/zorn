patch jobs base #{{ir_hash}} {
    struct Task {
        id: u64,
        retries: u32,
    }

    fn jobs.init() -> JobState {
        return JobState { current: Job::Running(Task { id: 5u64, retries: 0u32 }), history: [Job::Failed(3u32), Job::Waiting] };
    }

    migrate Task#{{type_hash:Task}} -> Task (old) {
        return Task { retries: 1u32, ..old };
    }
}
