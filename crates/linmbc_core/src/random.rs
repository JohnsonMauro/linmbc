//! The randomness timed actions need: a uniform sample for random delays.
//!
//! A small `SplitMix64` keeps the crate free of an RNG dependency and makes tests
//! deterministic with a fixed seed. Tap jitter needs no cryptographic quality.

pub trait Random {
    /// Uniform in `[low, high]`.
    fn uniform(&mut self, low: f64, high: f64) -> f64;
}

/// Steele, Lea and Flood's `SplitMix64` (2014).
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl Random for SplitMix64 {
    fn uniform(&mut self, low: f64, high: f64) -> f64 {
        // 53 random bits -> [0, 1]
        #[allow(clippy::cast_precision_loss)]
        let unit = (self.next_u64() >> 11) as f64 / ((1u64 << 53) - 1) as f64;
        low + (high - low) * unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_stays_in_range_and_spreads() {
        let mut rng = SplitMix64::new(42);
        let samples: Vec<f64> = (0..1000).map(|_| rng.uniform(100.0, 900.0)).collect();
        assert!(samples.iter().all(|s| (100.0..=900.0).contains(s)));
        assert!(samples.iter().any(|s| *s < 200.0) && samples.iter().any(|s| *s > 800.0));
    }

    #[test]
    fn same_seed_same_sequence() {
        let (mut a, mut b) = (SplitMix64::new(7), SplitMix64::new(7));
        assert_eq!(a.next_u64(), b.next_u64());
    }
}
