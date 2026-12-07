use std::ffi::c_void;

type Table = Vec<Box<[u8; 4096]>>;

#[unsafe(no_mangle)]
pub extern "C" fn table_create(count: usize) -> *mut c_void {
    let mut table = Vec::with_capacity(count);
    for _ in 0..count {
        let mut block = Box::new([0u8; 4096]);
        block[0] = 1;
        block[4095] = 2;
        table.push(block);
    }
    Box::into_raw(Box::new(table)).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn table_checksum(ptr: *const c_void) -> u64 {
    let table = unsafe { &*ptr.cast::<Table>() };
    table.iter().map(|block| u64::from(block[0]) + u64::from(block[4095])).sum()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn table_destroy(ptr: *mut c_void) {
    drop(unsafe { Box::from_raw(ptr.cast::<Table>()) });
}
