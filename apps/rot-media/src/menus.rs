use crate::cmd::Command;
use rot_core::recent::Recent;
use rot_ui::{FileActions, Menu, MenuBar, MenuItem, MenuSpec, recent_item};

use rot_core::fmt::clock;
use rot_playback::player::{Chapter, Lists, Track, TrackKind};

pub const PLAYBACK: usize = 2;
pub const AUDIO: usize = 3;
pub const SUBTITLES: usize = 4;
pub const VIDEO: usize = 5;

pub const ASPECTS: [(&str, &str); 4] = [
    ("Automatic", "-1"),
    ("16:9", "16:9"),
    ("4:3", "4:3"),
    ("2.35:1", "2.35:1"),
];

pub const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

pub fn speed_label(s: f64) -> String {
    format!("{s}×")
}

pub fn bar(recent: &Recent) -> MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        fullscreen: true,
        file: vec![
            MenuItem::new("Open…", Command::Open),
            MenuItem::new("Open folder…", Command::OpenFolder),
            MenuItem::new("Open URL…", Command::OpenUrl),
            MenuItem::new("Sign in to Plex…", Command::PlexSignIn),
            MenuItem::new("Sign out of Plex", Command::PlexSignOut),
            recent_item(recent.iter()),
            MenuItem::separator(),
            MenuItem::new("Save queue as…", Command::SaveQueue),
            MenuItem::separator(),
        ]
        .into_iter()
        .chain(FileActions::items())
        .chain([
            MenuItem::separator(),
            MenuItem::new("Properties", Command::Properties),
        ])
        .collect(),
        edit: vec![
            MenuItem::new("Copy location", Command::Copy),
            MenuItem::new("Select all", Command::SelectAll),
        ],
        view: vec![
            MenuItem::new("Now playing", Command::PageNow),
            MenuItem::new("Queue", Command::PageQueue),
            MenuItem::separator(),
            MenuItem::new("Picture in picture", Command::Pip),
        ],
        menus: vec![
            ("Playback".to_string(), playback(false, false, false)),
            ("Audio".to_string(), audio(&Lists::default())),
            ("Subtitles".to_string(), subtitles(&Lists::default(), true)),
            ("Video".to_string(), video(0, false, true, &[], 0)),
        ],
        ..MenuSpec::default()
    })
}

pub fn playback(repeat_one: bool, repeat_all: bool, shuffle: bool) -> Vec<MenuItem> {
    let speeds = SPEEDS
        .iter()
        .enumerate()
        .map(|(i, s)| MenuItem::new(speed_label(*s), format!("speed.{i}")))
        .collect();
    vec![
        MenuItem::new("Play or pause", Command::PlayPause),
        MenuItem::new("Stop", Command::Stop),
        MenuItem::new("Next", Command::Next),
        MenuItem::new("Previous", Command::Previous),
        MenuItem::separator(),
        MenuItem::new("Seek forward", Command::SeekForward),
        MenuItem::new("Seek back", Command::SeekBack),
        MenuItem::new("Next frame", Command::FrameStep),
        MenuItem::new("Previous frame", Command::FrameBack),
        MenuItem::separator(),
        MenuItem::submenu("Speed", Menu::new(speeds)),
        MenuItem::new("A-B loop", Command::AbLoop),
        MenuItem::new("Repeat one", Command::RepeatOne).checkable(repeat_one),
        MenuItem::new("Repeat all", Command::RepeatAll).checkable(repeat_all),
        MenuItem::new("Shuffle", Command::Shuffle).checkable(shuffle),
        MenuItem::separator(),
        MenuItem::new("Mute", Command::Mute),
        MenuItem::new("Volume up", Command::VolumeUp),
        MenuItem::new("Volume down", Command::VolumeDown),
        MenuItem::separator(),
        MenuItem::new("Screenshot", Command::Screenshot),
        MenuItem::new("Screenshot with subtitles", Command::ScreenshotSubs),
        MenuItem::new("Clear queue", Command::ClearQueue),
        MenuItem::separator(),
        MenuItem::new("Play selected", "lib.play"),
        MenuItem::new("Add selected to queue", "lib.enqueue"),
    ]
}

fn track_items(tracks: &[&Track], prefix: &str, off: bool, group: u16) -> Vec<MenuItem> {
    let mut v: Vec<MenuItem> = Vec::new();
    if off {
        let none = tracks.iter().all(|t| !t.selected);
        v.push(MenuItem::new("Off", format!("{prefix}.off")).radio(group, none));
    }
    for t in tracks {
        let label = format!("{}  {}", t.label(), t.codec)
            .trim()
            .replace('&', "&&");
        v.push(MenuItem::new(label, format!("{prefix}.{}", t.id)).radio(group, t.selected));
    }
    if v.is_empty() {
        v.push(MenuItem::new("(no tracks)", "").disabled());
    }
    v
}

fn of(lists: &Lists, kind: TrackKind) -> Vec<&Track> {
    lists.tracks_of(kind).collect()
}

pub fn audio(lists: &Lists) -> Vec<MenuItem> {
    vec![
        MenuItem::submenu(
            "Track",
            Menu::new(track_items(&of(lists, TrackKind::Audio), "audio", false, 1)),
        ),
        MenuItem::new("Next track", Command::AudioNext),
        MenuItem::separator(),
        MenuItem::new("Delay +0.1 s", Command::AudioDelayUp),
        MenuItem::new("Delay -0.1 s", Command::AudioDelayDown),
    ]
}

pub fn subtitles(lists: &Lists, visible: bool) -> Vec<MenuItem> {
    vec![
        MenuItem::submenu(
            "Track",
            Menu::new(track_items(&of(lists, TrackKind::Sub), "sub", true, 2)),
        ),
        MenuItem::new("Next track", Command::SubtitleNext),
        MenuItem::new("Load subtitle file…", Command::AddSubtitle),
        MenuItem::new("Visible", Command::SubVisible).checkable(visible),
        MenuItem::separator(),
        MenuItem::new("Delay +0.1 s", Command::SubDelayUp),
        MenuItem::new("Delay -0.1 s", Command::SubDelayDown),
        MenuItem::new("Larger", Command::SubLarger),
        MenuItem::new("Smaller", Command::SubSmaller),
    ]
}

pub fn chapters(chapters: &[Chapter], current: i64) -> Vec<MenuItem> {
    let mut v: Vec<MenuItem> = chapters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let title = if c.title.is_empty() {
                format!("Chapter {}", i + 1)
            } else {
                c.title.clone()
            };
            let label = format!("{}  {}", clock(c.time), title).replace('&', "&&");
            MenuItem::new(label, format!("chapter.{i}")).radio(3, i64::try_from(i) == Ok(current))
        })
        .collect();
    if v.is_empty() {
        v.push(MenuItem::new("(no chapters)", "").disabled());
    }
    v
}

pub fn video(
    aspect: usize,
    deinterlace: bool,
    hwdec: bool,
    marks: &[Chapter],
    current: i64,
) -> Vec<MenuItem> {
    let aspects = ASPECTS
        .iter()
        .enumerate()
        .map(|(i, (l, _))| MenuItem::new(*l, format!("aspect.{i}")).radio(4, i == aspect))
        .collect();
    vec![
        MenuItem::submenu("Aspect ratio", Menu::new(aspects)),
        MenuItem::new("Deinterlace", Command::Deinterlace).checkable(deinterlace),
        MenuItem::new("Rotate", Command::Rotate),
        MenuItem::new("Equalizer…", Command::Equalizer),
        MenuItem::new("Hardware decoding", Command::Hwdec).checkable(hwdec),
        MenuItem::separator(),
        MenuItem::submenu("Chapters", Menu::new(chapters(marks, current))),
        MenuItem::new("Next chapter", Command::ChapterNext),
        MenuItem::new("Previous chapter", Command::ChapterPrev),
    ]
}
