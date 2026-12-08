//! ticks: 1
//! expect-state: {"signed_narrow":[-128,127],"signed_to_unsigned":[0,255],"unsigned_to_signed":[0,127],"unsigned_narrow":255,"widened":-128}

struct State {
    signed_input: [i16; 2],
    unsigned_input: [u16; 2],
    signed_narrow: [i8; 2],
    signed_to_unsigned: [u8; 2],
    unsigned_to_signed: [i8; 2],
    unsigned_narrow: u8,
    widened: i64,
}

cell counter {
    state: State;
    caps: [];
}

fn counter.init() -> State {
    return State {
        signed_input: [-128, 127],
        unsigned_input: [0, 127],
        signed_narrow: [0; 2],
        signed_to_unsigned: [0; 2],
        unsigned_to_signed: [0; 2],
        unsigned_narrow: 0,
        widened: 0,
    };
}

fn counter.step(inout s: State, dt: f64) -> void {
    s.signed_narrow[0] = cast<i8>(s.signed_input[0]);
    s.signed_narrow[1] = cast<i8>(s.signed_input[1]);
    s.signed_to_unsigned[0] = cast<u8>(s.signed_input[0] + 128);
    s.signed_to_unsigned[1] = cast<u8>(s.signed_input[1] + 128);
    s.unsigned_to_signed[0] = cast<i8>(s.unsigned_input[0]);
    s.unsigned_to_signed[1] = cast<i8>(s.unsigned_input[1]);
    s.unsigned_narrow = cast<u8>(s.unsigned_input[1] + 128);
    s.widened = cast<i64>(s.signed_narrow[0]);
}
