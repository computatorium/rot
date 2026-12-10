const SEED: u64 = 0x517c_c1b7_2722_0a95;

fn mix(h: u64, word: u64) -> u64 {
    (h.rotate_left(5) ^ word).wrapping_mul(SEED)
}

pub fn fast_hash(bytes: &[u8]) -> u64 {
    let (words, rest) = bytes.as_chunks::<8>();
    let mut h = mix(0, bytes.len() as u64);
    for w in words {
        h = mix(h, u64::from_le_bytes(*w));
    }
    let tail = rest
        .iter()
        .enumerate()
        .fold(0u64, |v, (i, b)| v | (u64::from(*b) << (8 * i)));
    mix(h, tail)
}
