use std::{hint::black_box, time::Instant};
#[link(name = "pilot", kind = "static")]
extern "C" {
    fn pilot_string(p: *const u8, n: usize) -> usize;
    fn blood_last_trap_code() -> i32;
}
fn main() {
    let mut times = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        for _ in 0..100000 {
            // Static storage covers all three bytes through return.
            unsafe {
                assert_eq!(pilot_string(black_box(b"abc".as_ptr()), 3), 3);
                assert_eq!(blood_last_trap_code(), 0);
            }
        }
        times.push(start.elapsed().as_nanos() / 100000);
    }
    times.sort_unstable();
    println!("checked call {} ns", times[15]);
}
