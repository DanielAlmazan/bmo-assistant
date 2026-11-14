//! Tiny seedable random source (xorshift64*) for blinks and glances.

/// Deterministic pseudo-random numbers; quality only needs to fool eyes.
#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        // Zero is the one state xorshift never leaves.
        Self(seed.max(1))
    }

    /// Uniform in `[0, 1)`, like `Math.random()`.
    pub(crate) fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let bits = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        bits as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `[min, max)`.
    pub(crate) fn range(&mut self, min: f64, max: f64) -> f64 {
        min + self.next() * (max - min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_in_range() {
        let mut rng = Rng::new(0);
        for _ in 0..10_000 {
            let n = rng.next();
            assert!((0.0..1.0).contains(&n));
            let r = rng.range(-5.0, 5.0);
            assert!((-5.0..5.0).contains(&r));
        }
    }
}
