//! ticks: 1
//! expect-state: "Active"

enum Mode { Off, Ready, Active }

cell counter {
    state: Mode;
    caps: [];
}

fn counter.init() -> Mode {
    return Mode::Ready;
}

fn counter.step(inout s: Mode, dt: f64) -> void {
    assert s == Mode::Ready;
    s = Mode::Active;
}
