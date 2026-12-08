/// Cold-restart seed: an integer marker and an inert step. It needs no capabilities.
struct MarkState {
    marker: i64,
    step_size: i64,
}

cell marker {
    state: MarkState;
    caps: [];
    invariant: state.marker >= 0;
}

fn marker.init() -> MarkState {
    return MarkState { marker: 41, step_size: 1 };
}

fn marker.step(inout s: MarkState, dt: f64) -> void {}
