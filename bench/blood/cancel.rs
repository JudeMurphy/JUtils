use std::sync::atomic::{AtomicBool, Ordering::*};
#[link(name = "pilot", kind = "static")]
unsafe extern "C" {
    fn pilot_string(p: *const u8, n: usize) -> usize;
    fn blood_last_trap_code() -> i32;
}
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn request(_: i32) {
    STOP.store(true, SeqCst)
}
fn main() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = request as *const () as usize;
        assert_eq!(libc::sigaction(libc::SIGUSR1, &sa, std::ptr::null_mut()), 0);
        let d = vec![b'x'; 100 << 20];
        let (tx, rx) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            tx.send(libc::pthread_self()).unwrap();
            let a = pilot_string(d.as_ptr(), d.len());
            let code = blood_last_trap_code();
            (a, code, STOP.load(SeqCst))
        });
        let tid = rx.recv().unwrap();
        let port = libc::pthread_mach_thread_np(tid);
        unsafe extern "C" {
            fn thread_info(t: u32, flavor: i32, out: *mut i32, count: *mut u32) -> i32;
        }
        loop {
            let mut buf = [0i32; 32];
            let mut len = 32;
            assert_eq!(thread_info(port, 3, buf.as_mut_ptr(), &mut len), 0);
            if buf[0] > 0 || buf[1] >= 10000 {
                break;
            }
        }
        assert_eq!(libc::pthread_kill(tid, libc::SIGUSR1), 0);
        while !STOP.load(SeqCst) {
            assert!(!h.is_finished());
            std::thread::yield_now()
        }
        let t = std::time::Instant::now();
        assert!(!h.is_finished());
        let x = h.join().unwrap();
        println!("cancel {:?} {}ms after flag", x, t.elapsed().as_millis());
        assert_eq!(x, (100 << 20, 0, true));
    }
}
