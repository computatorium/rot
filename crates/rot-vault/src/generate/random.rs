pub fn below(n: usize) -> Result<usize, String> {
    if n == 0 {
        return Err("nothing to choose from".into());
    }
    let n = n as u64;
    let limit = u64::MAX - (u64::MAX % n);
    loop {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).map_err(|e| format!("no random numbers: {e}"))?;
        let v = u64::from_le_bytes(b);
        if v < limit {
            return Ok((v % n) as usize);
        }
    }
}

pub fn pick<T: Copy>(items: &[T]) -> Result<T, String> {
    let i = below(items.len())?;
    items
        .get(i)
        .copied()
        .ok_or_else(|| "nothing to choose from".to_string())
}

pub fn shuffle<T>(items: &mut [T]) -> Result<(), String> {
    for i in (1..items.len()).rev() {
        let j = below(i + 1)?;
        items.swap(i, j);
    }
    Ok(())
}
