//! Seeded random numbers for tests (SplitMix64).

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `0..bound`; `bound` must not be zero.
    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    /// Changes, removes, adds or repeats something, mostly characters that matter in JSON.
    pub fn damage(&mut self, bytes: &mut Vec<u8>) {
        const COMMON: &[u8] = b"{}[]\",:\\u0129.eE+- \r\tntf\x00\xff\xed";
        let at = self.below(bytes.len() + 1);
        let byte = COMMON[self.below(COMMON.len())];
        match self.below(5) {
            0 => bytes.insert(at, byte),
            1 => bytes.truncate(at),
            2 => {
                let copy = bytes[at..].to_vec();
                bytes.extend(copy);
            }
            3 if at < bytes.len() => {
                bytes.remove(at);
            }
            _ if at < bytes.len() => bytes[at] = byte,
            _ => {}
        }
    }
}
