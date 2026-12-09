use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_theme::Rgba;

pub fn available() -> bool {
    Cmd::tool("grim").is_ok() && Cmd::tool("slurp").is_ok()
}

pub fn pick() -> Result<Option<Rgba>> {
    let cancel = CancelToken::new();
    let chosen = Cmd::tool("slurp")?.arg("-p").capture(&cancel)?;
    if !chosen.success() {
        if chosen.stderr_str().contains("cancel") {
            return Ok(None);
        }
        bail!("{}", chosen.describe_failure("slurp"));
    }
    let at = chosen.stdout_str().trim().to_owned();
    let shot = Cmd::tool("grim")?
        .args(["-g", &at, "-t", "ppm", "-"])
        .capture(&cancel)?;
    if !shot.success() {
        bail!("{}", shot.describe_failure("grim"));
    }
    match parse_ppm(&shot.stdout) {
        Some(c) => Ok(Some(c)),
        None => bail!("grim returned a picture that is not a binary PPM"),
    }
}

fn token<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    loop {
        match data.get(*pos)? {
            b'#' => {
                while *data.get(*pos)? != b'\n' {
                    *pos += 1;
                }
            }
            c if c.is_ascii_whitespace() => *pos += 1,
            _ => break,
        }
    }
    let start = *pos;
    while data.get(*pos).is_some_and(|c| !c.is_ascii_whitespace()) {
        *pos += 1;
    }
    data.get(start..*pos)
}

fn number(data: &[u8], pos: &mut usize) -> Option<u32> {
    std::str::from_utf8(token(data, pos)?).ok()?.parse().ok()
}

pub fn parse_ppm(data: &[u8]) -> Option<Rgba> {
    let mut pos = 0;
    if token(data, &mut pos)? != b"P6" {
        return None;
    }
    let (w, h, max) = (
        number(data, &mut pos)?,
        number(data, &mut pos)?,
        number(data, &mut pos)?,
    );
    if w == 0 || h == 0 || max == 0 || max > 255 {
        return None;
    }
    let px = data.get(pos + 1..pos + 4)?;
    let scale = |v: u8| Rgba::quantize(f64::from(v) * 255.0 / f64::from(max));
    match *px {
        [r, g, b] => Some(Rgba::rgb(scale(r), scale(g), scale(b))),
        _ => None,
    }
}
