// Port of Are We Fast Yet's Permute benchmark (MIT, see AWFY-LICENSE.md).
use std::hint::black_box;

const CAPACITY: usize = 11;

struct Permuter {
    count: i32,
    v: [i32; CAPACITY],
}

fn swap_elements(p: &mut Permuter, i: usize, j: usize) {
    let tmp = p.v[i];
    p.v[i] = p.v[j];
    p.v[j] = tmp;
}

fn permute_prefix(p: &mut Permuter, n: usize) {
    p.count += 1;
    if n != 0 {
        let n1 = n - 1;
        permute_prefix(p, n1);
        // AWFY visits i = n1, n1 - 1, ..., 0.
        for i in (0..n).rev() {
            swap_elements(p, n1, i);
            permute_prefix(p, n1);
            swap_elements(p, n1, i);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    let size = size as usize;
    let mut p = Permuter {
        count: 0,
        v: [0; CAPACITY],
    };
    // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
    for (i, value) in p.v[..size].iter_mut().enumerate() {
        *value = i as i32;
    }
    // Keep the initial array, every swap, and the restored array observable at the boundary.
    permute_prefix(black_box(&mut p), size);
    black_box(&p);
    for (i, &value) in p.v[..size].iter().enumerate() {
        if value != i as i32 {
            return 0;
        }
    }
    p.count as u64
}
