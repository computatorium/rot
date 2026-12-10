use crate::model::Entry;

const fn entry(
    group: &'static str,
    label: &'static str,
    keywords: &'static [&'static str],
) -> Entry {
    Entry {
        group,
        label,
        keywords,
    }
}

const DISPLAYS: &[Entry] = &[
    entry("Displays", "Enabled", &["monitor", "turn off", "screen"]),
    entry(
        "Displays",
        "Resolution and refresh rate",
        &["resolution", "refresh", "hz", "mode", "monitor"],
    ),
    entry("Displays", "Scale", &["scaling", "hidpi", "zoom", "size"]),
    entry("Displays", "Custom scale", &["scaling", "zoom"]),
    entry("Displays", "Position X", &["arrange", "layout"]),
    entry("Displays", "Position Y", &["arrange", "layout"]),
    entry(
        "Displays",
        "Rotation",
        &["orientation", "portrait", "flip", "transform"],
    ),
    entry("Apply", "Apply changes", &["save", "keep", "revert"]),
];

const SOUND: &[Entry] = &[
    entry(
        "Output",
        "Output device",
        &["default", "speakers", "headphones"],
    ),
    entry("Output", "Volume", &["loudness", "level"]),
    entry("Output", "Mute", &["silence"]),
    entry("Input", "Input device", &["default", "microphone"]),
    entry(
        "Applications",
        "Applications",
        &["per application", "volume"],
    ),
];

const NETWORK: &[Entry] = &[
    entry("Radios", "Airplane mode", &["flight", "wireless", "radio"]),
    entry("Wi-Fi", "Wi-Fi", &["wireless", "wifi", "internet", "ssid"]),
    entry("Devices", "Ethernet", &["wired", "ip", "address"]),
    entry("VPN", "VPN", &["tunnel", "wireguard", "openvpn", "private"]),
    entry("VPN", "Import a connection", &["ovpn", "wireguard"]),
];

const BLUETOOTH: &[Entry] = &[
    entry("Adapter", "Bluetooth", &["wireless", "power", "on", "off"]),
    entry("Adapter", "Discoverable", &["visible"]),
    entry("Adapter", "Search for devices", &["scan", "pair"]),
    entry("Devices", "Devices", &["pair", "connect", "headphones"]),
];

const POWER: &[Entry] = &[
    entry(
        "Profile",
        "Power profile",
        &["performance", "balanced", "saver"],
    ),
    entry("Battery", "Battery", &["charge", "charging"]),
];

const NOTIFICATIONS: &[Entry] = &[
    entry(
        "Do not disturb",
        "Do not disturb",
        &["mute", "silence", "focus"],
    ),
    entry(
        "Muted applications",
        "Muted applications",
        &["mute", "silence", "application"],
    ),
];

const REGION: &[Entry] = &[
    entry("Language", "Language", &["locale", "system language"]),
    entry(
        "Formats",
        "Formats",
        &["date", "time", "number", "currency", "units", "measurement"],
    ),
    entry(
        "Keyboard",
        "Keyboard layout",
        &["input source", "layout", "language"],
    ),
];

const PRINTERS: &[Entry] = &[
    entry(
        "Printers",
        "Printers",
        &["print", "cups", "default printer"],
    ),
    entry("Print queue", "Queue", &["jobs", "cancel"]),
    entry(
        "Add a printer",
        "Search the network",
        &["discover", "ipp", "add"],
    ),
];

const DEFAULTS: &[Entry] = &[entry(
    "Open with",
    "Default applications",
    &["browser", "mail", "files", "handler", "mime", "open with"],
)];

const DATETIME: &[Entry] = &[
    entry("Clock", "Local time", &["clock", "now"]),
    entry("Clock", "Time zone", &["timezone", "region", "utc"]),
    entry(
        "Clock",
        "Automatic time",
        &["ntp", "network time", "synchronise", "sync"],
    ),
];

const USERS: &[Entry] = &[
    entry("Accounts", "Accounts", &["users", "people", "add user"]),
    entry("Account", "Password", &["change password", "login"]),
    entry("Account", "Full name", &["display name"]),
    entry("Account", "Administrator", &["admin", "sudo", "wheel"]),
];

const LOGIN: &[Entry] = &[
    entry(
        "Session",
        "Default session",
        &["desktop", "graphical", "tty"],
    ),
    entry("Login screen", "Show the time", &["clock", "greeter"]),
    entry(
        "Login screen",
        "Remember the last user",
        &["greeter", "name"],
    ),
    entry("Login screen", "Remember each user's session", &["greeter"]),
    entry(
        "Login screen",
        "Show asterisks while typing the password",
        &["greeter", "password", "mask"],
    ),
];

const UPDATES: &[Entry] = &[
    entry(
        "Pending updates",
        "Pending updates",
        &["upgrade", "packages", "pacman"],
    ),
    entry(
        "Background check",
        "Timer",
        &["automatic", "schedule", "check"],
    ),
    entry("Arch news", "Arch Linux news", &["announcements", "manual"]),
];

const ABOUT: &[Entry] = &[
    entry("System", "System", &["hostname", "kernel", "version", "os"]),
    entry("System", "Processor", &["cpu"]),
    entry("System", "Memory", &["ram"]),
    entry(
        "Report",
        "Copy system information",
        &["bug", "report", "copy"],
    ),
];

pub fn of(id: &str) -> &'static [Entry] {
    match id {
        super::displays::ID => DISPLAYS,
        super::sound::ID => SOUND,
        super::network::ID => NETWORK,
        super::bluetooth::ID => BLUETOOTH,
        super::power::ID => POWER,
        super::notifications::ID => NOTIFICATIONS,
        super::region::ID => REGION,
        super::printers::ID => PRINTERS,
        super::defaults::ID => DEFAULTS,
        super::datetime::ID => DATETIME,
        super::users::ID => USERS,
        super::login::ID => LOGIN,
        super::updates::ID => UPDATES,
        super::about::ID => ABOUT,
        _ => &[],
    }
}
