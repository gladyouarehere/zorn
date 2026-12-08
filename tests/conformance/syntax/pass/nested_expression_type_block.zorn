//! expect: ok
fn nested(inout value: Option<Handle<Node>>) -> void {
    if is_some(value) {
        while true {
            match value {
                Some(h) => { assert ((true)); break; }
                None => { return; }
            }
        }
    }
}
