// Port of Sieve from Are We Fast Yet.
const FLAG_COUNT: usize = 5000;

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(size: u32) -> u64 {
    let mut flags = [true; FLAG_COUNT];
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
