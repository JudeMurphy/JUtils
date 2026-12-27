// 255 vectors per batch keeps the 64 independent byte counters below overflow.
pub(crate) fn newlines(data: &[u8]) -> u64 {
    let (blocks, tail) = data.as_chunks::<64>();
    let mut total = memchr::memchr_iter(10, tail).count() as u64;
    for batch in blocks.chunks(255) {
        let mut counts = [0u8; 64];
        for b in batch {
            for i in 0..64 {
                counts[i] = counts[i].wrapping_add((b[i] == 10) as u8);
            }
        }
        total += counts.iter().map(|&x| u64::from(x)).sum::<u64>();
    }
    total
}

#[test]
fn newline_batches_and_tails_match_scalar_counts() {
    for n in [0, 1, 63, 64, 65, 16319, 16320, 16321, 32769, 131072] {
        let mut data = vec![b'\n'; n];
        assert_eq!(newlines(&data), n as u64);
        for i in (0..n).step_by(3) {
            data[i] = 0xff;
        }
        assert_eq!(newlines(&data), (n - n.div_ceil(3)) as u64);
    }
}
