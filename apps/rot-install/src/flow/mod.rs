pub mod disk;
pub mod network;
pub mod packages;
pub mod steps;
pub mod storage;
pub mod user;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Locale,
    Network,
    Disk,
    Storage,
    User,
    Packages,
    Review,
    Progress,
}

const FULL: [Screen; 9] = [
    Screen::Welcome,
    Screen::Locale,
    Screen::Network,
    Screen::Disk,
    Screen::Storage,
    Screen::User,
    Screen::Packages,
    Screen::Review,
    Screen::Progress,
];

const FIRSTBOOT: [Screen; 7] = [
    Screen::Welcome,
    Screen::Locale,
    Screen::Network,
    Screen::User,
    Screen::Packages,
    Screen::Review,
    Screen::Progress,
];

impl Screen {
    pub fn title(self) -> &'static str {
        match self {
            Screen::Welcome => "Welcome",
            Screen::Locale => "Language, keyboard, time zone",
            Screen::Network => "Network",
            Screen::Disk => "Where to install",
            Screen::Storage => "File system, encryption, swap",
            Screen::User => "User and computer name",
            Screen::Packages => "Profile, desktop and software",
            Screen::Review => "Review",
            Screen::Progress => "Installation",
        }
    }

    pub fn order(firstboot: bool) -> &'static [Screen] {
        if firstboot { &FIRSTBOOT } else { &FULL }
    }

    pub fn step(self, firstboot: bool, delta: i32) -> Option<Screen> {
        let o = Screen::order(firstboot);
        let i = i64::try_from(o.iter().position(|s| *s == self)?).ok()? + i64::from(delta);
        o.get(usize::try_from(i).ok()?).copied()
    }
}
