//! PipeWire through `wpctl`: reading a volume and the `pactl subscribe`
//! lines that mean "something about the sound changed".

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vol {
    pub percent: u16,
    pub muted: bool,
}

/// `wpctl get-volume` output: `Volume: 0.45` or `Volume: 0.45 [MUTED]`.
pub fn parse_wpctl(out: &str) -> Option<Vol> {
    let rest = out.trim().strip_prefix("Volume:")?.trim();
    let mut it = rest.split_whitespace();
    let v: f64 = it.next()?.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some(Vol {
        percent: (v * 100.0).round().min(1000.0) as u16,
        muted: it.any(|w| w == "[MUTED]"),
    })
}

/// The volume of a `wpctl` target (`@DEFAULT_AUDIO_SINK@` or a node id).
pub fn get_volume(target: &str) -> Option<Vol> {
    let out = Cmd::tool("wpctl")
        .ok()?
        .args(["get-volume", target])
        .capture(&CancelToken::new())
        .ok()?;
    out.success().then(|| parse_wpctl(&out.stdout_str()))?
}

/// The object kind of a `pactl subscribe` line (`Event 'change' on
/// sink-input #5` is `sink-input`).
pub fn event_kind(line: &str) -> Option<&str> {
    let rest = line.split_once(" on ")?.1;
    rest.split([' ', '#']).next().filter(|k| !k.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpctl_output_parses() {
        assert_eq!(
            parse_wpctl("Volume: 0.45\n"),
            Some(Vol {
                percent: 45,
                muted: false
            })
        );
        assert_eq!(
            parse_wpctl("Volume: 1.20 [MUTED]\n"),
            Some(Vol {
                percent: 120,
                muted: true
            })
        );
        assert_eq!(parse_wpctl("Volume: abc"), None);
        assert_eq!(parse_wpctl(""), None);
        assert_eq!(parse_wpctl("Volume: -1"), None);
    }

    #[test]
    fn event_kinds() {
        assert_eq!(event_kind("Event 'change' on sink #52"), Some("sink"));
        assert_eq!(
            event_kind("Event 'new' on sink-input #9"),
            Some("sink-input")
        );
        assert_eq!(event_kind("Event 'change' on server #0"), Some("server"));
        assert_eq!(event_kind("nonsense"), None);
    }
}
