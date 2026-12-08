import signed;
import small;
struct State { negatives: signed::Bag, octets: small::Bag }
cell counts { state: State; }
fn counts.init() -> State {
    let mut negatives = signed::Bag { values: seq_new() };
    seq_push(inout negatives.values, -9);
    seq_push(inout negatives.values, -3);
    let mut octets = small::Bag { values: seq_new() };
    seq_push(inout octets.values, 250);
    seq_push(inout octets.values, 255);
    return State { negatives: move negatives, octets: move octets };
}
fn counts.step(inout s: State, dt: f64) -> void {}
fn counts.signed_count(in s: State) -> usize { return signed::above(in s.negatives, -9); }
fn counts.byte_count(in s: State) -> usize { return small::above(in s.octets, 250); }
