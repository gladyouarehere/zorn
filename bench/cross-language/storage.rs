// Port of Are We Fast Yet's Storage benchmark (MIT, see AWFY-LICENSE.md).
use std::hint::black_box;

enum Tree {
    Leaf(Box<[u64]>),
    Branch(Box<[Tree]>),
}

fn build(depth: u32, seed: &mut u32, count: &mut u64, slots: &mut usize) -> Tree {
    *count += 1;
    if depth == 1 {
        *seed = (*seed * 1309 + 13849) & 65535;
        let len = (*seed % 10 + 1) as usize;
        *slots += len;
        Tree::Leaf(vec![0; len].into_boxed_slice())
    } else {
        Tree::Branch((0..4).map(|_| build(depth - 1, seed, count, slots)).collect())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(_size: u32) -> u64 {
    let (mut seed, mut count, mut slots) = (74755, 0, 0);
    let tree = build(7, &mut seed, &mut count, &mut slots);
    black_box(&tree);
    let root_len = match &tree {
        Tree::Leaf(values) => values.len(),
        Tree::Branch(children) => children.len(),
    };
    assert_eq!(root_len, 4);
    assert_eq!((seed, count, slots), (37891, 5461, 22420));
    drop(tree);
    count
}
