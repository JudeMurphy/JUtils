use regex::bytes::Regex;
use std::{hint::black_box, sync::OnceLock, time::Instant};
#[cfg_attr(feature = "scalar", link(name = "scalar", kind = "static"))]
#[cfg_attr(not(feature = "scalar"), link(name = "kern", kind = "static"))]
extern "C" {
    fn blood_last_trap_code() -> i32;
    fn pilot_k(
        d: *const u8,
        n: usize,
        k: usize,
        p: *const u8,
        l: usize,
        o: *mut usize,
        c: usize,
    ) -> usize;
}
const N: &[u8] = b"needle";
fn blood(d: &[u8], k: usize, o: &mut [usize]) -> usize {
    // Both buffers live through this synchronous call. The last argument
    // bounds the writable slice in elements. A trap invalidates the result.
    unsafe {
        let x = pilot_k(
            d.as_ptr(),
            d.len(),
            k,
            N.as_ptr(),
            6,
            o.as_mut_ptr(),
            o.len(),
        );
        assert_eq!(blood_last_trap_code(), 0);
        x
    }
}
fn sep(b: u8) -> bool {
    b <= 32 || b"{}[],:\"".contains(&b)
}
fn rust(d: &[u8], k: usize, o: &mut [usize], fast: bool) -> usize {
    static F: OnceLock<Regex> = OnceLock::new();
    static G: OnceLock<Regex> = OnceLock::new();
    let n = d.len();
    match k {
        0 if fast => memchr::memmem::find(d, N).unwrap_or(n),
        0 => d.windows(6).position(|x| x == N).unwrap_or(n),
        1 if fast => F
            .get_or_init(|| Regex::new("(?i-u)needle").unwrap())
            .find(d)
            .map_or(n, |m| m.start()),
        1 => {
            let mut i = 0;
            while i + 6 <= n {
                let Some(t) = memchr::memchr2(b'n', b'N', &d[i..]) else {
                    return n;
                };
                i += t;
                if d[i..].get(..6).is_some_and(|v| v.eq_ignore_ascii_case(N)) {
                    return i;
                }
                i += 1
            }
            n
        }
        2 => {
            let mut count = 0;
            for i in memchr::memchr_iter(10, d) {
                o[count] = i + 1;
                count += 1
            }
            count
        }
        3 => {
            let (mut i, mut count) = (0, 0);
            while i < n {
                let c = d[i];
                if c > 32 {
                    o[count] = i;
                    count += 1;
                    if c == 34 {
                        i += 1 + string(&d[i + 1..])
                    } else if !sep(c) {
                        while i + 1 < n && !sep(d[i + 1]) {
                            i += 1
                        }
                    }
                }
                i += 1
            }
            count
        }
        4 => std::str::from_utf8(d).is_ok() as usize,
        _ if fast => G
            .get_or_init(|| Regex::new("(?s-u)a.b").unwrap())
            .is_match(d) as usize,
        _ => d.windows(3).any(|p| p[0] == 97 && p[2] == 98) as usize,
    }
}
fn rnd(s: &mut u64) -> usize {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s as usize
}
fn same(d: &[u8], k: usize, o: &mut [usize]) -> usize {
    let n = d.len();
    let mut i = 0;
    if k < 2 {
        while i + 6 <= n {
            let mut j = 0;
            while j < 6 {
                let mut c = d[i + j];
                if k == 1 && c >= 65 && c <= 90 {
                    c += 32
                }
                if c != N[j] {
                    break;
                }
                j += 1
            }
            if j == 6 {
                return i;
            }
            i += 1
        }
        return n;
    }
    if k == 2 {
        let mut count = 0;
        while i < n {
            if d[i] == 10 {
                o[count] = i + 1;
                count += 1
            }
            i += 1
        }
        return count;
    }
    if k != 4 {
        return rust(d, k, o, false);
    }
    let (mut left, mut lo, mut hi) = (0, 128, 191);
    while i < n {
        let c = d[i];
        i += 1;
        if left > 0 {
            if c < lo || c > hi {
                return 0;
            }
            left -= 1;
            lo = 128;
            hi = 191
        } else if c >= 128 {
            if c < 194 || c > 244 {
                return 0;
            }
            left = 1;
            if c >= 224 {
                left = 2
            }
            if c >= 240 {
                left = 3
            }
            if c == 224 {
                lo = 160
            }
            if c == 237 {
                hi = 159
            }
            if c == 240 {
                lo = 144
            }
            if c == 244 {
                hi = 143
            }
        }
    }
    (left == 0) as usize
}
fn string(d: &[u8]) -> usize {
    let mut i = 0;
    while i < d.len() {
        match d[i] {
            0..=31 | 34 => break,
            92 if i + 1 < d.len() => i += 1,
            _ => {}
        }
        i += 1
    }
    i
}
fn main() {
    let mut seed = 49;
    let scalar = cfg!(feature = "scalar");
    let n = 100 << 20;
    let mut data = b"{\"id\":123,\"message\":\"order processing completed successfully\"}\n"
        .repeat(n / 60 + 1);
    data.truncate(n);
    assert_eq!(data.len(), n);
    // At most ten token starts per record in the generated corpus.
    let mut a = vec![0; n / 3 + 128];
    let mut b = vec![0; a.len()];
    for k in [0, 1, 2, 3, 5, 4] {
        if k == 4 {
            for p in data.chunks_exact_mut(64) {
                p[33..35].copy_from_slice("é".as_bytes());
            }
        }
        let run = |buf: &mut [usize], native: bool| {
            let d = black_box(&data);
            if !native {
                blood(d, k, buf)
            } else if scalar {
                same(d, k, buf)
            } else {
                rust(d, k, buf, true)
            }
        };
        let expected = run(&mut b, true);
        assert_eq!(run(&mut a, false), expected);
        if k == 2 || k == 3 {
            assert_eq!(a[..expected], b[..expected]);
        }
        let mut times = [vec![], vec![]];
        let mut first = 0;
        for i in 0..30 {
            first = if i % 2 == 0 {
                rnd(&mut seed) % 2
            } else {
                1 - first
            };
            for j in [first, 1 - first] {
                let start = Instant::now();
                let result = run(if j == 0 { &mut a } else { &mut b }, j == 1);
                times[j].push(start.elapsed().as_nanos());
                assert_eq!(result, expected);
            }
        }
        let ms = times.map(|mut t| {
            t.sort_unstable();
            (t[14] + t[15]) as f64 / 2e6
        });
        println!(
            "{} Blood/Rust ms {:.3} {:.3}",
            [
                "literal",
                "ASCII fold",
                "newlines",
                "JSON starts",
                "UTF-8",
                "glob"
            ][k],
            ms[0],
            ms[1]
        );
    }
}
