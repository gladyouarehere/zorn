struct Log {
    data: Bytes,
    ticks: u64,
}

cell counter {
    state: Log;
    caps: [];
}

fn counter.init() -> Log {
    let mut b = bytes_new();
    bytes_push(inout b, 0x68);
    bytes_push(inout b, 0xC3);
    return Log { data: move b, ticks: 0 };
}

fn counter.step(inout s: Log, dt: f64) -> void {
    s.ticks += 1;
    bytes_push(inout s.data, 0xA9);
}
