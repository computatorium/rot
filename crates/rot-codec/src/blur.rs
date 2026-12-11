pub fn box_blur(rgba: &mut [u8], w: usize, h: usize, radius: usize, passes: usize) {
    for _ in 0..passes {
        axis(rgba, w, h, radius, true);
        axis(rgba, w, h, radius, false);
    }
}

fn axis(buf: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let index = |line: usize, i: usize| {
        if horizontal {
            (line * w + i) * 4
        } else {
            (i * w + line) * 4
        }
    };
    let mut prefix = vec![[0u32; 4]; len + 1];
    for line in 0..lines {
        for i in 0..len {
            let p = buf
                .get(index(line, i)..index(line, i) + 4)
                .and_then(|p| <[u8; 4]>::try_from(p).ok())
                .map_or([0; 4], |p| p.map(u32::from));
            let before = prefix.get(i).copied().unwrap_or([0; 4]);
            if let Some(slot) = prefix.get_mut(i + 1) {
                *slot = [0, 1, 2, 3].map(|c| {
                    before.get(c).copied().unwrap_or(0) + p.get(c).copied().unwrap_or(0)
                });
            }
        }
        for i in 0..len {
            let (lo, hi) = (i.saturating_sub(r), (i + r + 1).min(len));
            let n = (hi - lo) as u32;
            let (a, b) = (
                prefix.get(lo).copied().unwrap_or([0; 4]),
                prefix.get(hi).copied().unwrap_or([0; 4]),
            );
            if let Some(p) = buf.get_mut(index(line, i)..index(line, i) + 4) {
                for (c, out) in p.iter_mut().enumerate() {
                    let sum = b.get(c).copied().unwrap_or(0) - a.get(c).copied().unwrap_or(0);
                    *out = ((sum + n / 2) / n.max(1)) as u8;
                }
            }
        }
    }
}

pub fn premultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 255 {
            for v in &mut p[..3] {
                *v = ((u32::from(*v) * a + 127) / 255) as u8;
            }
        }
    }
}

pub fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for v in &mut p[..3] {
                *v = ((u32::from(*v) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}
