const MAX_CHARS: usize = 100;

pub fn score(password: &str, inputs: &[&str]) -> (u8, f64) {
    let limited = password
        .char_indices()
        .nth(MAX_CHARS)
        .and_then(|(at, _)| password.get(..at))
        .unwrap_or(password);
    let result = zxcvbn::zxcvbn(limited, inputs);
    (u8::from(result.score()), result.guesses_log10())
}

pub fn label(score: u8) -> &'static str {
    match score {
        0 => "Very weak",
        1 => "Weak",
        2 => "Fair",
        3 => "Good",
        _ => "Strong",
    }
}
