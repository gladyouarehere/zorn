struct Log {
    ticks: u64,
}

cell counter {
    state: Log;
    caps: [];
}

fn counter.init() -> Log {
    return Log { ticks: 0 };
}

fn counter.step(inout s: Log, dt: f64) -> void {
    s.ticks += 1;
}
