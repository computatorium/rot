use rot_ui::{Rgba, Tone};

pub const LINES: usize = 6;

fn verdict(pass: bool) -> (&'static str, Tone) {
    if pass {
        ("Pass", Tone::Success)
    } else {
        ("Fail", Tone::Urgent)
    }
}

pub fn over(fg: Rgba, bg: Rgba) -> Rgba {
    let bg = bg.with_alpha(255);
    if fg.a == 255 {
        fg
    } else {
        bg.mix(&fg.with_alpha(255), f64::from(fg.a) / 255.0)
    }
}

fn apca_use(lc: f64) -> (&'static str, Tone) {
    let a = lc.abs();
    if a >= 90.0 {
        ("fluent body text", Tone::Success)
    } else if a >= 75.0 {
        ("body text", Tone::Success)
    } else if a >= 60.0 {
        ("large text and content", Tone::Success)
    } else if a >= 45.0 {
        ("headlines", Tone::Warning)
    } else if a >= 30.0 {
        ("spot text", Tone::Warning)
    } else if a >= 15.0 {
        ("non-text elements", Tone::Warning)
    } else {
        ("not readable", Tone::Urgent)
    }
}

pub fn report(fg: Rgba, bg: Rgba) -> Vec<(String, Tone)> {
    let fg = over(fg, bg);
    let bg = bg.with_alpha(255);
    let ratio = fg.contrast(&bg);
    let mut lines = vec![(format!("WCAG contrast ratio {ratio:.2}:1"), Tone::Normal)];
    for (name, need) in [
        ("AA normal text (4.5:1)", 4.5),
        ("AA large text (3:1)", 3.0),
        ("AAA normal text (7:1)", 7.0),
        ("AAA large text (4.5:1)", 4.5),
    ] {
        let (word, tone) = verdict(ratio >= need);
        lines.push((format!("{name}: {word}"), tone));
    }
    let lc = fg.apca(&bg);
    let (what, tone) = apca_use(lc);
    lines.push((format!("APCA Lc {lc:.1}: {what}"), tone));
    lines
}
