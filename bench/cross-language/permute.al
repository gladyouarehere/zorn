// Port of Are We Fast Yet's Permute benchmark (MIT, see AWFY-LICENSE.md).
// The host writes size at runtime; AWFY's own input is six elements.
struct Permuter {
    count: i32,
    v: [i32; 11],
}

struct State {
    checksum: u64,
    size: u32,
}

cell permute {
    state: State;
    caps: [];
    // Eleven elements make 823,059,745 calls, the largest count that fits AWFY's i32.
    invariant: state.size > 0 && state.size <= 11;
}

fn permute.init() -> State {
    return State { checksum: 0, size: 6 };
}

fn swap_elements(inout p: Permuter, i: usize, j: usize) -> void {
    let tmp = p.v[i];
    p.v[i] = p.v[j];
    p.v[j] = tmp;
}

fn permute_prefix(inout p: Permuter, n: usize) -> void {
    p.count += 1;
    if n != 0 {
        let n1 = n - 1;
        permute_prefix(inout p, n1);
        // AWFY visits i = n1, n1 - 1, ..., 0.
        for k in 0usize..n {
            let i = n1 - k;
            swap_elements(inout p, n1, i);
            permute_prefix(inout p, n1);
            swap_elements(inout p, n1, i);
        }
    }
}

fn permute.step(inout s: State, _dt: f64) -> void {
    let size = cast<usize>(s.size);
    let mut p: Permuter = Permuter { count: 0, v: [0; _] };
    // Distinct elements make every swap move data; AWFY's zero-filled array cannot show one.
    for i in 0usize..size {
        p.v[i] = cast<i32>(i);
    }
    permute_prefix(inout p, size);
    // Every swap is undone after its recursive call, so the array must be restored.
    let mut restored = true;
    for i in 0usize..size {
        restored = restored && p.v[i] == cast<i32>(i);
    }
    if restored {
        s.checksum = cast<u64>(p.count);
    } else {
        s.checksum = 0;
    }
}
