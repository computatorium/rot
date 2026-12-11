use rot_sys::process::run_tool;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TimeState {
    pub timezone: String,
    pub local: String,
    pub ntp: bool,
    pub can_ntp: bool,
    pub synchronized: bool,
}

pub fn parse_state(text: &str) -> TimeState {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')))
            .unwrap_or_default()
            .trim()
    };
    let yes = |k: &str| get(k) == "yes";
    TimeState {
        timezone: get("Timezone").to_string(),
        local: get("TimeUSec").to_string(),
        ntp: yes("NTP"),
        can_ntp: yes("CanNTP"),
        synchronized: yes("NTPSynchronized"),
    }
}

pub fn state() -> Result<TimeState, String> {
    run_tool("timedatectl", &["show"]).map(|t| parse_state(&t))
}

pub fn set_ntp(on: bool) -> Result<(), String> {
    run_tool(
        "timedatectl",
        &["set-ntp", if on { "true" } else { "false" }],
    )
    .map(|_| ())
}

pub fn zones() -> Result<Vec<String>, String> {
    run_tool("timedatectl", &["list-timezones", "--no-pager"]).map(|t| {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    })
}

pub fn set_timezone(zone: &str) -> Result<(), String> {
    if zone.is_empty() || zone.starts_with('-') || zone.chars().any(char::is_control) {
        return Err(format!("{zone:?} is not a time zone name"));
    }
    run_tool("timedatectl", &["set-timezone", "--", zone]).map(|_| ())
}
