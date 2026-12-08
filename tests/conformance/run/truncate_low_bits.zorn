//! ticks: 1
//! expect-state: {"to_signed":-128,"to_unsigned":65535,"same_width":-1}

struct State {
    wide_unsigned: u16,
    wide_signed: i64,
    narrow_unsigned: u8,
    to_signed: i8,
    to_unsigned: u16,
    same_width: i8,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        wide_unsigned: 0x1180,
        wide_signed: -1,
        narrow_unsigned: 255,
        to_signed: 0,
        to_unsigned: 0,
        same_width: 0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.to_signed = truncate<i8>(s.wide_unsigned);
    s.to_unsigned = truncate<u16>(s.wide_signed);
    s.same_width = truncate<i8>(s.narrow_unsigned);
}
