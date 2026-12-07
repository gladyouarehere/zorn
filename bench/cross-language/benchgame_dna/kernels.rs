// Box-allocated trees and scalar FASTA kernels, called by the native I/O adapter.
struct Node {
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
}
fn make_tree(depth: u32) -> Box<Node> {
    Box::new(Node {
        left: if depth > 0 {
            Some(make_tree(depth - 1))
        } else {
            None
        },
        right: if depth > 0 {
            Some(make_tree(depth - 1))
        } else {
            None
        },
    })
}
fn check(node: &Node) -> u64 {
    1 + match (&node.left, &node.right) {
        (Some(left), Some(right)) => check(left) + check(right),
        (None, None) => 0,
        _ => panic!("malformed tree"),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn tree_new(depth: u32) -> *mut std::ffi::c_void {
    Box::into_raw(make_tree(depth)).cast()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tree_check(root: *const std::ffi::c_void) -> u64 {
    check(unsafe { &*root.cast::<Node>() })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tree_drop(root: *mut std::ffi::c_void) {
    drop(unsafe { Box::from_raw(root.cast::<Node>()) });
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fasta(size: u32, tables: *const u8, output: *mut u8) -> usize {
    let t = unsafe { std::slice::from_raw_parts(tables, 620) };
    let cap = size as usize + size as usize / 60 + 256;
    let out = unsafe { std::slice::from_raw_parts_mut(output, cap) };
    let n = size as usize / 10;
    let lengths = [2 * n, 3 * n, size as usize - 5 * n];
    let headers = [543, 565, 590];
    let header_lens = [22, 25, 30];
    let (mut p, mut seed) = (0, 42u32);
    let ip = [
        0.27, 0.12, 0.12, 0.27, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02,
    ];
    let hp = [
        0.3029549426680,
        0.1979883004921,
        0.1975473066391,
        0.3015094502008,
    ];
    let (mut iub, mut homo) = ([0.0; 15], [0.0; 4]);
    let mut sum = 0.0;
    for i in 0..15 {
        sum += ip[i];
        iub[i] = sum;
    }
    sum = 0.0;
    for i in 0..4 {
        sum += hp[i];
        homo[i] = sum;
    }
    for r in 0..3 {
        out[p..p + header_lens[r]].copy_from_slice(&t[headers[r]..headers[r] + header_lens[r]]);
        p += header_lens[r];
        for i in 0..lengths[r] {
            let base = if r == 0 {
                t[i % 287]
            } else {
                seed = (seed * 3877 + 29573) % 139968;
                let random = seed as f64 / 139968.0;
                let mut index = 0;
                if r == 1 {
                    while index < 14 && random >= iub[index] {
                        index += 1;
                    }
                    b"acgtBDHKMNRSVWY"[index]
                } else {
                    while index < 3 && random >= homo[index] {
                        index += 1;
                    }
                    b"acgt"[index]
                }
            };
            out[p] = base;
            p += 1;
            if i % 60 == 59 {
                out[p] = b'\n';
                p += 1;
            }
        }
        if lengths[r] % 60 != 0 {
            out[p] = b'\n';
            p += 1;
        }
    }
    p
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn revcomp(
    input: *const u8,
    len: usize,
    tables: *const u8,
    output: *mut u8,
) -> usize {
    let input = unsafe { std::slice::from_raw_parts(input, len) };
    let t = unsafe { std::slice::from_raw_parts(tables, 620) };
    let out = unsafe { std::slice::from_raw_parts_mut(output, len + len / 60 + 256) };
    let (mut pos, mut p) = (0, 0);
    while pos < len {
        assert_eq!(input[pos], b'>');
        while pos < len {
            let c = input[pos];
            pos += 1;
            out[p] = c;
            p += 1;
            if c == b'\n' {
                break;
            }
        }
        let start = pos;
        while pos < len && input[pos] != b'>' {
            pos += 1;
        }
        let (mut cursor, mut line) = (pos, 0);
        while cursor > start {
            cursor -= 1;
            let c = input[cursor];
            if c != b'\n' && c != b'\r' {
                let other = t[287 + c as usize];
                assert_ne!(other, 0);
                out[p] = other;
                p += 1;
                line += 1;
                if line == 60 {
                    out[p] = b'\n';
                    p += 1;
                    line = 0;
                }
            }
        }
        if line != 0 {
            out[p] = b'\n';
            p += 1;
        }
    }
    p
}
