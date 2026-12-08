pub struct Bag { values: Seq<Element> }

pub fn above(in bag: Bag, threshold: Element) -> usize {
    let mut count = 0usize;
    for i in 0..seq_len(in bag.values) {
        if bag.values[i] > threshold { count += 1; }
    }
    return count;
}
