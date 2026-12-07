// Port of Are We Fast Yet's List benchmark (MIT, see AWFY-LICENSE.md).
struct Node {
    _value: u32,
    next: Option<Box<Node>>,
}

type Link<'a> = Option<&'a Node>;

fn make_list(length: u32) -> Option<Box<Node>> {
    if length == 0 { None } else {
        let mut node = Box::new(Node { _value: length, next: None });
        node.next = make_list(length - 1);
        Some(node)
    }
}

fn shorter(mut x: Link<'_>, mut y: Link<'_>) -> bool {
    while let Some(node) = y {
        match x { None => return true, Some(node) => x = node.next.as_deref() }
        y = node.next.as_deref();
    }
    false
}

fn tail<'a>(x: Link<'a>, y: Link<'a>, z: Link<'a>) -> Link<'a> {
    if shorter(y, x) {
        let a = tail(x.unwrap().next.as_deref(), y, z);
        let b = tail(y.unwrap().next.as_deref(), z, x);
        let c = tail(z.unwrap().next.as_deref(), x, y);
        tail(a, b, c)
    } else { z }
}

fn length(node: &Node) -> u64 {
    match node.next.as_deref() {
        Some(next) => 1 + length(next),
        None => 1,
    }
}

fn run() -> u64 {
    let (x, y, z) = (make_list(15), make_list(10), make_list(6));
    let result = tail(x.as_deref(), y.as_deref(), z.as_deref()).expect("List: empty result");
    let length = length(result);
    assert_eq!(length, 10, "List oracle mismatch");
    length
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(_: u32) -> u64 { run() }

// A separate executable measures requested live allocation bytes; timing builds omit it.
#[cfg(list_profile)]
mod profile {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    pub struct Counting;
    static ENABLED: AtomicBool = AtomicBool::new(false);
    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() && ENABLED.load(Ordering::Relaxed) {
                let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
                PEAK.fetch_max(live, Ordering::Relaxed);
            }
            ptr
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if ENABLED.load(Ordering::Relaxed) { LIVE.fetch_sub(layout.size(), Ordering::Relaxed); }
            unsafe { System.dealloc(ptr, layout) };
        }
    }
    #[global_allocator]
    static ALLOCATOR: Counting = Counting;
    pub fn measure() {
        ENABLED.store(true, Ordering::Relaxed);
        let result = super::run();
        ENABLED.store(false, Ordering::Relaxed);
        assert_eq!(LIVE.load(Ordering::Relaxed), 0);
        println!("{{\"result\":{result},\"peak_heap_bytes\":{}}}", PEAK.load(Ordering::Relaxed));
    }
}
#[cfg(list_profile)]
fn main() { profile::measure(); }
