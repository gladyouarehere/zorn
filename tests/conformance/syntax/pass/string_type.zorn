//! expect: ok
struct Note {
    text: String,
    history: [String; 2],
}

fn join(inout t: String, move extra: String, in view: String) -> String {
    string_push_str(inout t, "é\u{1F642}\0");
    string_append(inout t, in view);
    return move extra;
}
