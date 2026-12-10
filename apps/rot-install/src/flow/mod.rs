pub mod disk;
pub mod network;
pub mod packages;
pub mod review;
pub mod steps;
pub mod storage;
pub mod user;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Locale,
    Network,
    Kind,
    Disk,
    Storage,
    User,
    Packages,
    Review,
    Progress,
}

const FULL: [Screen; 10] = [
    Screen::Welcome,
    Screen::Locale,
    Screen::Network,
    Screen::Kind,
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
            Screen::Welcome => "Welcome to Rot",
            Screen::Locale => "Language and keyboard",
            Screen::Network => "Network",
            Screen::Kind => "Installation type",
            Screen::Disk => "Disk",
            Screen::Storage => "Encryption",
            Screen::User => "Your account",
            Screen::Packages => "Software",
            Screen::Review => "Review",
            Screen::Progress => "Installing",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Screen::Welcome => "Click Start to begin the installation.",
            Screen::Locale => "Choose your language, keyboard and time zone.",
            Screen::Network => "Rot downloads its software while it installs.",
            Screen::Kind => "Choose how to install Rot.",
            Screen::Disk => "Choose where to install Rot.",
            Screen::Storage => "Protect your files if this computer is lost or stolen.",
            Screen::User => "Create the account you will use to sign in.",
            Screen::Packages => "Choose what to install with Rot.",
            Screen::Review => "Check everything before the installation begins.",
            Screen::Progress => "This takes a few minutes. Please keep the computer on.",
        }
    }

    pub fn outcome(ok: bool, dry_run: bool) -> (&'static str, &'static str) {
        match (ok, dry_run) {
            (true, true) => ("Done", "Nothing was changed. This was a dry run."),
            (true, false) => ("Done", "Rot is installed. Restart to start using it."),
            (false, _) => ("Installation stopped", "Rot could not be installed."),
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
