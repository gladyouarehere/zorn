//! expect: ok
/// Leading item doc.
// Leading item comment.
struct Data {
    /// Leading field doc.
    value: i64, // Trailing field.
    // Before struct close.
} // Trailing item.
enum Mode {
    // Leading variant.
    On, // Trailing variant.
    Off,
}
cell counter {
    // Leading member.
    state: Data; // Trailing member.
    caps: [];
}
fn inspect(in x: Data, mode: Mode) -> void {
    // Leading statement.
    let sum = x.value + // Interior expression comment moves to leading statement.
        1; // Trailing statement.
    match mode {
        // Leading arm.
        Mode::On => {}, // Trailing arm.
        _ => {},
    }
    // Before block close.
}
