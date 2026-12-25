//! Keep the original MT19937 fixture, shuffle and fuzz streams reproducible.
use rand_mt::Mt;

pub struct Seed(Mt);
impl Seed {
    pub fn new(seed: u64) -> Self {
        let key = [seed as u32, (seed >> 32) as u32];
        Self(Mt::new_with_key(key.into_iter().take(if key[1] == 0 {
            1
        } else {
            2
        })))
    }

    pub fn below(&mut self, exclusive: usize) -> usize {
        let bits = exclusive.ilog2() + 1;
        loop {
            let value = (self.0.next_u32() >> (32 - bits)) as usize;
            if value < exclusive {
                return value;
            }
        }
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }

    // The original generator sampled with replacement using 53-bit fractions.
    #[cfg(test)]
    pub fn sample(&mut self, alphabet: &[u8], n: usize) -> Vec<u8> {
        (0..n)
            .map(|_| {
                let hi = u64::from(self.0.next_u32() >> 5);
                let lo = u64::from(self.0.next_u32() >> 6);
                let x = ((hi << 26) | lo) as f64 / (1u64 << 53) as f64;
                alphabet[(x * alphabet.len() as f64) as usize]
            })
            .collect()
    }
}

#[test]
fn stable_streams() {
    let mut r = Seed::new(71);
    assert_eq!(
        std::array::from_fn(|_| r.below(20000)),
        [10608, 16661, 277, 8681, 5072, 6529]
    );
    let mut r = Seed::new(4903);
    assert_eq!((r.below(4), r.below(4095) + 1), (1, 2549));
    assert_eq!(r.sample(b":\t\n\naa 0123\r", 1), b":");
    let mut order = [0, 1, 2, 3, 4, 5, 6];
    Seed::new(431).shuffle(&mut order);
    assert_eq!(order, [3, 1, 6, 4, 5, 0, 2]);
}
