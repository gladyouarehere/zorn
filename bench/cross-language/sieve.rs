// Port of Sieve from Are We Fast Yet.
/// # Safety
/// `scratch` must point to `size` writable, initialized booleans, exclusively borrowed for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn awfy_kernel(size: u32, scratch: *mut bool) -> u64 {
    let flags = unsafe { std::slice::from_raw_parts_mut(scratch, size as usize) };
    flags.fill(true);
    let mut prime_count = 0i32;
    let limit = size as i32;
    for i in 2..=limit {
        if flags[(i - 1) as usize] {
            prime_count += 1;
            let mut k = i + i;
            while k <= limit {
                flags[(k - 1) as usize] = false;
                k += i;
            }
        }
    }
    prime_count as u64
}
