#![forbid(unsafe_code)]
mod audio;
mod backup;
mod bluetooth;
mod boot;
mod care;
mod defaults;
mod display;
mod doctor;
mod encryption;
mod firewall;
mod hardware;
mod login;
mod network;
mod pkg;
mod power;
mod privacy;
mod profile;
mod secureboot;
mod service;
mod shortcuts;
mod snapshot;
mod store;
mod sys;
mod theme;
mod time;
mod ui;
mod user;

use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use rot_core::usage;

const AFTER_HELP: &str = "\
Exit status:
  0  success
  1  the command failed
  2  bad usage, or `doctor` found errors

Other tools, for what `rot` does not cover:
  join Wi-Fi, edit connections  nmcli, or Settings
  pair Bluetooth devices        bluetoothctl, or Settings
  language, keyboard            localectl
  host name                     hostnamectl
  passwords of users            passwd
  printers                      lpadmin, lpstat
  default applications          xdg-mime
  disks                         udisksctl
  firmware                      fwupdmgr
  sessions                      loginctl
  notifications, media          rot-shell msg
  window manager                rot-wm msg
  passwords vault               rot-secrets

Run `rot help COMMAND` or `rot COMMAND --help` for the details of one command; `man rot-COMMAND` has the same text.";

#[derive(Parser)]
#[command(
    name = "rot",
    version,
    about = "Manage a Rot system",
    long_about = "Manage a Rot system: packages, updates, snapshots, backups, the boot loader, the firewall, displays, themes and configuration.\n\nEverything that Settings can change for Rot itself is available here, so a Rot system can be run without the graphical tools.",
    after_help = AFTER_HELP,
    propagate_version = true
)]
struct Cli {
    #[arg(
        long,
        global = true,
        help = "Print JSON instead of text (refused, exit 2, by commands that report nothing)"
    )]
    json: bool,

    #[arg(
        short = 'y',
        long,
        global = true,
        help = "Answer yes to every confirmation (needed when there is no terminal)"
    )]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Priority {
    Emerg,
    Alert,
    Crit,
    Err,
    Warning,
    Notice,
    Info,
    Debug,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(
        about = "Summarise this system",
        long_about = "Show the operating system, kernel, machine, package counts, pending updates and failed services in one screen.",
        after_help = "Examples:\n  rot status\n  rot status --updates\n  rot status --json"
    )]
    Status {
        #[arg(
            long,
            help = "Check for updates now instead of using the last recorded check"
        )]
        updates: bool,
    },

    #[command(
        about = "Check the system for problems",
        long_about = "Run every health check (configuration, services, disk space, firmware, boot loader, pending reboot, .pacnew files and more) and print one line per check with the consequence and the fix.\n\nExits with status 2 when a check finds an error, so it can gate a script.",
        after_help = "Examples:\n  rot doctor\n  rot doctor --offline --json\n  rot repair --dry-run"
    )]
    Doctor {
        #[arg(long, help = "Skip checks that need the network")]
        offline: bool,
    },

    #[command(
        about = "Fix problems found by doctor",
        long_about = "Fix the problems `rot doctor` reports, for the checks that have an automatic repair. Each repair shows its commands and asks before running them. Checks without a repair print what to do by hand.",
        after_help = "Examples:\n  rot repair --dry-run\n  rot repair pacnew\n  rot repair --yes"
    )]
    Repair {
        #[arg(
            value_name = "CHECK",
            help = "Only repair these checks (names as printed by `rot doctor`); default is every fixable problem"
        )]
        checks: Vec<String>,

        #[arg(long, help = "Show what would be done and change nothing")]
        dry_run: bool,

        #[arg(long, help = "Skip checks that need the network")]
        offline: bool,
    },

    #[command(
        about = "List the hardware and what Rot recommends for it",
        long_about = "Show the machine, CPU, graphics, displays, network adapters, batteries and Bluetooth, with the groups and optional packages Rot recommends for them."
    )]
    Hardware,

    #[command(
        about = "Check for problems and notify the user",
        long_about = "Look for pending updates, a needed reboot, failed backups or snapshots, disk health warnings and low disk space, and post a desktop notification for each new problem. Runs from the rot-care user timer and path units; each class can be turned off under care.* in rot config."
    )]
    Care {
        #[command(subcommand)]
        cmd: Option<care::CareCmd>,
    },

    #[command(
        about = "Read the system journal",
        long_about = "Read the system journal with sensible defaults: this boot, warnings and worse, no pager. A thin front end to journalctl, which does the real work and has many more options.",
        after_help = "Examples:\n  rot logs\n  rot logs -u NetworkManager -p info --since -1h\n  rot logs --kernel --boot -1\n  rot logs -f -g 'error|fail'"
    )]
    Logs {
        #[arg(short, long, help = "Only this systemd unit")]
        unit: Option<String>,

        #[arg(
            short,
            long,
            value_enum,
            default_value = "warning",
            help = "Show this priority and worse"
        )]
        priority: Priority,

        #[arg(
            short = 'S',
            long,
            allow_hyphen_values = true,
            help = "Start time, e.g. -1h, yesterday or '2025-01-31 12:00'"
        )]
        since: Option<String>,

        #[arg(
            short = 'U',
            long,
            allow_hyphen_values = true,
            help = "End time, same forms as --since"
        )]
        until: Option<String>,

        #[arg(
            short,
            long,
            default_value = "0",
            allow_hyphen_values = true,
            help = "Boot to read: 0 is this one, -1 the previous one"
        )]
        boot: i32,

        #[arg(long, conflicts_with = "boot", help = "Read every recorded boot")]
        all_boots: bool,

        #[arg(short, long, help = "Kernel messages only")]
        kernel: bool,

        #[arg(long, help = "Read the user journal instead of the system one")]
        user: bool,

        #[arg(
            short,
            long,
            help = "Only entries matching this case-insensitive pattern"
        )]
        grep: Option<String>,

        #[arg(short = 'n', long, help = "Show only the last N entries")]
        lines: Option<u32>,

        #[arg(short, long, help = "Keep printing new entries as they arrive")]
        follow: bool,
    },

    #[command(
        about = "Show or change the boot loader settings",
        long_about = "Show the firmware, boot loader, boot partitions, boot entries and installed kernels, or change the default entry and the menu timeout. Without a subcommand this is `rot boot show`. Changes run with root through sudo and ask first."
    )]
    Boot {
        #[command(subcommand)]
        cmd: Option<boot::BootCmd>,
    },

    #[command(
        about = "Search the repositories",
        long_about = "Search the package repositories by name and description. Every term must match.",
        after_help = "Examples:\n  rot search firefox\n  rot search terminal emulator --json"
    )]
    Search {
        #[arg(value_name = "TERM", help = "Words to look for")]
        terms: Vec<String>,
    },

    #[command(
        about = "Install packages",
        long_about = "Install packages from the repositories. Shows what will be installed, asks, then runs pacman as root. Groups of related packages are in `rot group`.",
        after_help = "Examples:\n  rot add htop ripgrep\n  rot add --yes restic"
    )]
    Add {
        #[arg(required = true, value_name = "PACKAGE", help = "Packages to install")]
        packages: Vec<String>,
    },

    #[command(
        about = "Remove packages",
        long_about = "Remove packages and the dependencies nothing else needs. Shows what will be removed and asks first.",
        after_help = "Example:\n  rot remove htop"
    )]
    Remove {
        #[arg(required = true, value_name = "PACKAGE", help = "Packages to remove")]
        packages: Vec<String>,
    },

    #[command(
        about = "List installed packages",
        long_about = "List the installed packages, one per line. By default every package; --explicit shows only those you asked for and --foreign those that are not from a repository."
    )]
    List {
        #[arg(short, long, help = "Only packages you installed on purpose")]
        explicit: bool,

        #[arg(
            short,
            long,
            help = "Only packages that are not in a repository (for example from the AUR)"
        )]
        foreign: bool,
    },

    #[command(
        about = "Show one package",
        long_about = "Show the details of a package and the Rot groups it belongs to."
    )]
    Info {
        #[arg(help = "Package name")]
        package: String,
    },

    #[command(
        about = "Upgrade the system",
        long_about = "Upgrade every package. Unread Arch news is shown first and needs confirmation, because some upgrades need manual steps. After the upgrade run `rot doctor` to look for .pacnew files and a pending reboot.\n\nWith --check nothing is installed: the pending upgrades are listed instead.\n\nThe daily check runs from rot-update-check.timer; show or change it with `rot update-timer [on|off]`.",
        after_help = "Examples:\n  rot update\n  rot update --check\n  rot update --check --json"
    )]
    Update {
        #[arg(long, help = "List pending upgrades and change nothing")]
        check: bool,

        #[arg(
            long,
            requires = "check",
            help = "Store the result of --check for `rot status` (used by the update timer)"
        )]
        record: bool,

        #[arg(long, help = "Do not stop for unread Arch news")]
        no_news: bool,

        #[arg(
            long,
            conflicts_with_all = ["check", "no_news"],
            help = "Only update Flatpak apps and, when enabled, AUR packages"
        )]
        extras: bool,
    },

    #[command(
        name = "update-timer",
        about = "Show or change the daily update check",
        long_about = "Without an argument, show whether the daily update check (rot-update-check.timer) is on. With on or off, switch it; that asks for administrator authorization through rot-helper, the same way Settings does.",
        after_help = "Examples:\n  rot update-timer\n  rot update-timer on"
    )]
    UpdateTimer {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<ui::Switch>,
    },

    #[command(
        about = "Show Arch Linux news",
        long_about = "Show the Arch Linux news published since your last full upgrade, or all recent items with --all."
    )]
    News {
        #[arg(long, help = "Show all recent items, not only the unread ones")]
        all: bool,
    },

    #[command(
        about = "Clear old packages from the package cache",
        long_about = "Remove cached package files except the newest versions, which are kept for downgrades."
    )]
    Clean {
        #[arg(
            short,
            long,
            default_value_t = 2,
            help = "How many versions of each package to keep"
        )]
        keep: u32,
    },

    #[command(
        about = "List or remove orphaned packages",
        long_about = "Orphans are packages that were installed as dependencies and that nothing needs any more. Without a subcommand they are listed."
    )]
    Orphans {
        #[command(subcommand)]
        cmd: Option<pkg::OrphansCmd>,
    },

    #[command(
        about = "Manage btrfs snapshots",
        long_about = "List, create, compare, remove and roll back to snapshots of the root file system (snapper). Most of these need root; run them with sudo. Without a subcommand this is `rot snapshot list`.",
        after_help = "Examples:\n  sudo rot snapshot list\n  sudo rot snapshot add -d 'before experiment'\n  sudo rot snapshot diff 12 0\n  sudo rot snapshot rollback 12 --dry-run"
    )]
    Snapshot {
        #[command(subcommand)]
        cmd: Option<snapshot::SnapshotCmd>,
    },

    #[command(
        about = "Back up your files with restic",
        long_about = "Back up the folders set in the `backup` section of rot.toml to a restic repository, list and restore backups, and run the daily schedule. Without a subcommand this is `rot backup status`.",
        after_help = "Examples:\n  rot config set backup.repository /run/media/$USER/DISK/rot-backup\n  rot backup init\n  rot backup now\n  rot backup restore latest --target ~/restored"
    )]
    Backup {
        #[command(subcommand)]
        cmd: Option<backup::BackupCmd>,
    },

    #[command(
        about = "Install and remove groups of packages",
        long_about = "Groups are curated sets of packages (for example `audio`, `printing` or `firewall`) that Rot installs and removes together."
    )]
    Group {
        #[command(subcommand)]
        cmd: pkg::GroupCmd,
    },

    #[command(
        about = "Inspect the package catalog",
        long_about = "The catalog is the list of groups, desktops and profiles that Rot ships. These commands are for checking a catalog file and for seeing what a profile would install."
    )]
    Catalog {
        #[command(subcommand)]
        cmd: pkg::CatalogCmd,
    },

    #[command(
        about = "Install and remove desktop environments",
        long_about = "List the desktop environments in the catalog and install or remove one next to Rot's own."
    )]
    Desktop {
        #[command(subcommand)]
        cmd: pkg::DesktopCmd,
    },

    #[command(
        about = "Read and change configuration",
        long_about = "Read and change the configuration of Rot and its applications. Settings come in layers: the built-in defaults, the machine file /etc/rot/COMPONENT.toml and your file ~/.config/rot/COMPONENT.toml, and yours wins. Writes are validated against the component's schema before the file is touched, and take effect immediately in the running window manager and theme.\n\nThe component is `rot` unless --component says otherwise; `rot config list` shows them all.",
        after_help = "Examples:\n  rot config list\n  rot config get appearance.palette\n  rot config set appearance.palette nord\n  rot config --component wm set general.gaps_inner 8\n  rot config --component wm defaults"
    )]
    Config {
        #[arg(
            long,
            global = true,
            help = "Which component to use (see `rot config list`); default rot"
        )]
        component: Option<String>,
        #[command(subcommand)]
        cmd: sys::ConfigCmd,
    },

    #[command(
        about = "Export, compare and apply a portable profile",
        long_about = "A profile is a directory holding the groups, packages and settings of a system, so a second computer can be set up like this one."
    )]
    Profile {
        #[command(subcommand)]
        cmd: profile::ProfileCmd,
    },

    #[command(
        about = "Clear recent files, trash and temporary files",
        long_about = "Apply the privacy policy from the `privacy` section of rot.toml, or clear only the recent-files list."
    )]
    Privacy {
        #[command(subcommand)]
        cmd: privacy::PrivacyCmd,
    },

    #[command(
        about = "List or take back keys given to apps",
        long_about = "Apps can ask for keys that work while any app has focus, through the GlobalShortcuts portal; Rot asks you first and remembers what you allowed. List those keys, or take back everything one app was given."
    )]
    Shortcuts {
        #[command(subcommand)]
        cmd: shortcuts::ShortcutsCmd,
    },

    #[command(
        about = "Check or set up Secure Boot",
        long_about = "Show the Secure Boot state, or create Rot's own keys, enroll them with Microsoft's and switch to signed kernel images. Needs root and a firmware in setup mode."
    )]
    Secureboot {
        #[command(subcommand)]
        cmd: secureboot::SecureBootCmd,
    },

    #[command(
        about = "Disk encryption helpers",
        long_about = "Helpers for an encrypted root file system that Rot set up."
    )]
    Encryption {
        #[command(subcommand)]
        cmd: encryption::EncryptionCmd,
    },

    #[command(
        about = "Manage the firewall",
        long_about = "Rot's firewall (nftables) drops incoming connections except replies to your own traffic, local-network discovery and ping. These commands turn it on and off and open or close ports; the changes are kept in /etc/rot/firewall.d/50-rot.nft, checked with nft before they are applied, and need administrator authorization.",
        after_help = "Examples:\n  rot firewall status\n  rot firewall allow 22/tcp --from 192.168.0.0/16\n  rot firewall allow 8000-8010\n  rot firewall deny 23\n  rot firewall list"
    )]
    Firewall {
        #[command(subcommand)]
        cmd: firewall::FirewallCmd,
    },

    #[command(
        about = "Sound devices and volume",
        long_about = "List the sound devices and change the volume, mute and the default device, the same way the Sound page of Settings does. Without a subcommand this is `rot audio status`."
    )]
    Audio {
        #[command(subcommand)]
        cmd: Option<audio::AudioCmd>,
    },

    #[command(
        about = "Default applications",
        long_about = "Show which application handles the web, mail, files, text, images, video, music, PDF and terminal roles, and choose another. Without a subcommand this is `rot defaults status`."
    )]
    Defaults {
        #[command(subcommand)]
        cmd: Option<defaults::DefaultsCmd>,
    },

    #[command(
        about = "Login screen",
        long_about = "Show and change the greetd login screen: the greeter program, the session it starts and the text greeter's options. Changes ask for administrator authorization. Without a subcommand this is `rot login status`."
    )]
    Login {
        #[command(subcommand)]
        cmd: Option<login::LoginCmd>,
    },

    #[command(
        about = "Power profile and battery",
        long_about = "Show or change the power profile and show the battery. `rot battery` sets the charge limit. Without a subcommand this is `rot power status`."
    )]
    Power {
        #[command(subcommand)]
        cmd: Option<power::PowerCmd>,
    },

    #[command(
        about = "Network devices, Wi-Fi and VPN",
        long_about = "Show what NetworkManager reports and manage it: devices, Wi-Fi networks in range (join open, WPA, WPA3 and WPA-Enterprise networks, hidden ones too; WEP is refused), wired 802.1X, saved connection settings, a Wi-Fi hotspot, and VPN connections (WireGuard, OpenVPN, IPsec). Without a subcommand this is `rot network status`."
    )]
    Network {
        #[command(subcommand)]
        cmd: Option<network::NetworkCmd>,
    },

    #[command(
        about = "Bluetooth adapter and devices",
        long_about = "Turn Bluetooth on or off and connect, trust or forget devices. Pair new devices in Settings. Without a subcommand this is `rot bluetooth status`."
    )]
    Bluetooth {
        #[command(subcommand)]
        cmd: Option<bluetooth::BluetoothCmd>,
    },

    #[command(
        about = "Date, time and time zone",
        long_about = "Show the time and synchronisation, choose the time zone and turn automatic time on or off. Without a subcommand this is `rot time status`."
    )]
    Time {
        #[command(subcommand)]
        cmd: Option<time::TimeCmd>,
    },

    #[command(
        about = "Users who can sign in",
        long_about = "List, add, rename and remove users and give or take away administrator rights, through AccountsService. Without a subcommand this is `rot user list`."
    )]
    User {
        #[command(subcommand)]
        cmd: Option<user::UserCmd>,
    },

    #[command(
        about = "Failed, running and enabled services",
        long_about = "Show failed services and the state of one, and enable, disable or restart it. Without a subcommand this is `rot service failed`."
    )]
    Service {
        #[command(subcommand)]
        cmd: Option<service::ServiceCmd>,
    },

    #[command(
        about = "Limit how far the battery charges",
        long_about = "Show or set the battery charge limit of this computer."
    )]
    Battery {
        #[command(subcommand)]
        cmd: hardware::BatteryCmd,
    },

    #[command(
        about = "Fingerprint unlock",
        long_about = "Turn fingerprint unlock of the lock screen on or off."
    )]
    Fingerprint {
        #[command(subcommand)]
        cmd: hardware::FingerprintCmd,
    },

    #[command(
        about = "Lock the screen",
        long_about = "Lock the Rot session now, as the lock binding does: the screen goes dark at once and the lock screen (rot-lock) asks for your password, or for a finger when fingerprint unlock is on. Needs a running rot-wm.",
        after_help = "Examples:\n  rot lock"
    )]
    Lock,

    #[command(
        about = "Show and change display layout",
        long_about = "Show the outputs the window manager is driving and change their mode, scale, position and rotation. Settings are written to ~/.config/rot/wm.toml and applied to the running session at once. Needs a running rot-wm.",
        after_help = "Examples:\n  rot display list\n  rot display set DP-1 --mode 2560x1440@144 --scale 1.25\n  rot display set HDMI-A-1 --position 2560,0 --transform 90\n  rot display save"
    )]
    Display {
        #[command(subcommand)]
        cmd: display::DisplayCmd,
    },

    #[command(
        about = "Work with the theme",
        long_about = "Rot has one set of colours, the palette, from which every application and the window manager are themed. Choose the palette with `rot theme set`; `rot config` has the other appearance settings."
    )]
    Theme {
        #[command(subcommand)]
        cmd: theme::ThemeCmd,
    },

    #[command(
        about = "Remove Rot's layer, keeping your Arch system",
        long_about = "Hand the system back to plain Arch Linux: Rot's packages and defaults are removed and your files and other packages stay. Runs `rot-install --remove-layer`, shows what it will do and asks first."
    )]
    Uninstall {
        #[arg(long, help = "Show what would be removed and change nothing")]
        dry_run: bool,
    },

    #[command(
        about = "Print a shell completion script",
        long_about = "Print a completion script for the shell on standard output. Package installs put these in place already.",
        after_help = "Example:\n  rot completions fish > ~/.config/fish/completions/rot.fish"
    )]
    Completions {
        #[arg(help = "Shell to generate for")]
        shell: clap_complete::Shell,
    },

    #[command(
        hide = true,
        about = "Write the manual pages",
        long_about = "Write rot.1 and one page per subcommand into a directory. Used when packaging."
    )]
    Manpage {
        #[arg(
            value_name = "DIR",
            value_hint = clap::ValueHint::DirPath,
            help = "Directory to write into; created if missing"
        )]
        dir: std::path::PathBuf,
    },
}

fn reports(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Status { .. }
        | Cmd::Doctor { .. }
        | Cmd::Repair { .. }
        | Cmd::Hardware
        | Cmd::Logs { .. }
        | Cmd::Search { .. }
        | Cmd::List { .. }
        | Cmd::News { .. }
        | Cmd::Theme { .. } => true,
        Cmd::Catalog { cmd } => cmd.reports(),
        Cmd::Config { cmd, .. } => cmd.reports(),
        Cmd::Boot { cmd } => cmd.as_ref().is_none_or(boot::BootCmd::reports),
        Cmd::Update { check, record, .. } => *check && !*record,
        Cmd::Orphans { cmd } => cmd.as_ref().is_none_or(pkg::OrphansCmd::reports),
        Cmd::Snapshot { cmd } => cmd.as_ref().is_none_or(snapshot::SnapshotCmd::reports),
        Cmd::Backup { cmd } => cmd.as_ref().is_none_or(backup::BackupCmd::reports),
        Cmd::Group { cmd } => cmd.reports(),
        Cmd::Desktop { cmd } => cmd.reports(),
        Cmd::Profile { cmd } => cmd.reports(),
        Cmd::Privacy { cmd } => cmd.reports(),
        Cmd::Shortcuts { cmd } => cmd.reports(),
        Cmd::Secureboot { cmd } => cmd.reports(),
        Cmd::Firewall { cmd } => cmd.reports(),
        Cmd::Display { cmd } => cmd.reports(),
        Cmd::Battery { cmd } => cmd.reports(),
        Cmd::Fingerprint { cmd } => cmd.reports(),
        Cmd::UpdateTimer { state } => state.is_none(),
        Cmd::Audio { cmd } => cmd.as_ref().is_none_or(audio::AudioCmd::reports),
        Cmd::Defaults { cmd } => cmd.as_ref().is_none_or(defaults::DefaultsCmd::reports),
        Cmd::Login { cmd } => cmd.as_ref().is_none_or(login::LoginCmd::reports),
        Cmd::Power { cmd } => cmd.as_ref().is_none_or(power::PowerCmd::reports),
        Cmd::Network { cmd } => cmd.as_ref().is_none_or(network::NetworkCmd::reports),
        Cmd::Bluetooth { cmd } => cmd.as_ref().is_none_or(bluetooth::BluetoothCmd::reports),
        Cmd::Time { cmd } => cmd.as_ref().is_none_or(time::TimeCmd::reports),
        Cmd::User { cmd } => cmd.as_ref().is_none_or(user::UserCmd::reports),
        Cmd::Service { cmd } => cmd.as_ref().is_none_or(service::ServiceCmd::reports),
        Cmd::Add { .. }
        | Cmd::Remove { .. }
        | Cmd::Info { .. }
        | Cmd::Clean { .. }
        | Cmd::Encryption { .. }
        | Cmd::Uninstall { .. }
        | Cmd::Care { .. }
        | Cmd::Lock
        | Cmd::Completions { .. }
        | Cmd::Manpage { .. } => false,
    }
}

fn run(cli: Cli) -> Result<()> {
    let (json, yes) = (cli.json, cli.yes);
    if json && !reports(&cli.cmd) {
        usage!("--json does not apply to this command, which reports nothing to print");
    }
    match cli.cmd {
        Cmd::Status { updates } => sys::status(json, updates),
        Cmd::Doctor { offline } => doctor::doctor(json, offline),
        Cmd::Repair {
            checks,
            dry_run,
            offline,
        } => doctor::repair(json, yes, &checks, dry_run, offline),
        Cmd::Hardware => sys::hardware(json),
        Cmd::Care { cmd } => care::run(cmd),
        Cmd::Logs {
            unit,
            priority,
            since,
            until,
            boot,
            all_boots,
            kernel,
            user,
            grep,
            lines,
            follow,
        } => sys::logs(&sys::LogQuery {
            json,
            unit,
            priority,
            since,
            until,
            boot: (!all_boots).then_some(boot),
            kernel,
            user,
            grep,
            lines,
            follow,
        }),
        Cmd::Boot { cmd } => boot::run(json, yes, cmd),
        Cmd::Search { terms } => pkg::search(json, &terms),
        Cmd::Add { packages } => pkg::add(packages, yes),
        Cmd::Remove { packages } => pkg::remove(packages, yes),
        Cmd::List { explicit, foreign } => pkg::list(json, explicit, foreign),
        Cmd::Info { package } => pkg::info(&package),
        Cmd::Update {
            check,
            record,
            no_news,
            extras,
        } => pkg::update(json, yes, check, record, no_news, extras),
        Cmd::UpdateTimer { state } => service::update_timer(json, state),
        Cmd::News { all } => pkg::news(json, all),
        Cmd::Clean { keep } => pkg::clean(keep, yes),
        Cmd::Orphans { cmd } => pkg::orphans(json, yes, cmd),
        Cmd::Snapshot { cmd } => snapshot::run(json, yes, cmd),
        Cmd::Backup { cmd } => backup::run(json, yes, cmd),
        Cmd::Group { cmd } => pkg::group(json, yes, cmd),
        Cmd::Catalog { cmd } => pkg::catalog(json, cmd),
        Cmd::Desktop { cmd } => pkg::desktop(json, yes, cmd),
        Cmd::Config { component, cmd } => sys::config(json, component, cmd),
        Cmd::Profile { cmd } => profile::run(json, yes, cmd),
        Cmd::Privacy { cmd } => privacy::run(json, cmd),
        Cmd::Shortcuts { cmd } => shortcuts::run(json, cmd),
        Cmd::Secureboot { cmd } => secureboot::run(json, yes, cmd),
        Cmd::Encryption { cmd } => encryption::run(yes, cmd),
        Cmd::Firewall { cmd } => firewall::run(json, cmd),
        Cmd::Lock => display::lock(),
        Cmd::Display { cmd } => display::run(json, cmd),
        Cmd::Battery { cmd } => hardware::battery(json, cmd),
        Cmd::Fingerprint { cmd } => hardware::fingerprint(json, cmd),
        Cmd::Audio { cmd } => audio::run(json, cmd.unwrap_or(audio::AudioCmd::Status)),
        Cmd::Defaults { cmd } => defaults::run(json, cmd.unwrap_or(defaults::DefaultsCmd::Status)),
        Cmd::Login { cmd } => login::run(json, cmd.unwrap_or(login::LoginCmd::Status)),
        Cmd::Power { cmd } => power::run(json, cmd.unwrap_or(power::PowerCmd::Status)),
        Cmd::Network { cmd } => network::run(json, cmd.unwrap_or(network::NetworkCmd::Status)),
        Cmd::Bluetooth { cmd } => {
            bluetooth::run(json, cmd.unwrap_or(bluetooth::BluetoothCmd::Status))
        }
        Cmd::Time { cmd } => time::run(json, cmd.unwrap_or(time::TimeCmd::Status)),
        Cmd::User { cmd } => user::run(json, yes, cmd.unwrap_or(user::UserCmd::Status)),
        Cmd::Service { cmd } => service::run(
            json,
            cmd.unwrap_or(service::ServiceCmd::Status {
                unit: None,
                user: false,
            }),
        ),
        Cmd::Theme { cmd } => theme::run(json, cmd),
        Cmd::Uninstall { dry_run } => pkg::uninstall(yes, dry_run),
        Cmd::Manpage { dir } => {
            std::fs::create_dir_all(&dir)?;
            clap_mangen::generate_to(Cli::command(), &dir)?;
            Ok(())
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "rot", &mut std::io::stdout());
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    rot_sys::signal::default_sigpipe();
    rot_core::cli::finish("rot", run(Cli::parse()))
}
