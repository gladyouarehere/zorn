//! ticks: 2
//! expect-state: {"names":[{"chars":4,"text":"Ünal"},{"chars":3,"text":"Bo!"}],"last":{"chars":4,"text":"Ünal"},"total":7}

// Strings follow the ownership rules of Bytes (§§10.6.2, 10.6.18): moves, assignment that
// destroys the previous value, owned returns, array elements and in-borrowed temporaries.
struct State {
    names: [String; 2],
    last: String,
    total: usize,
}

cell counter {
    state: State;
    caps: [];
}

fn shout(in name: String) -> String {
    let mut out = string_slice(in name, 0, string_len(in name));
    string_push_str(inout out, "!");
    return move out;
}

fn counter.init() -> State {
    return State { names: [string_from("Ünal"), string_from("Bo")], last: string_new(), total: 0 };
}

fn counter.step(inout s: State, dt: f64) -> void {
    if string_len(in s.last) == 0 {
        s.names[1] = shout(in s.names[1]);
    }
    let copy = string_slice(in s.names[0], 0, string_len(in s.names[0]));
    s.last = move copy;
    s.total = string_len(in s.names[0]) + string_len(in s.names[1]) - string_char_count(in shout(in string_new()));
}
