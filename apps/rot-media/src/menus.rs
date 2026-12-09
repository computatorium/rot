use rot_ui::{Menu, MenuBar, MenuItem, MenuSpec};

use crate::player::{Chapter, Lists, Track, TrackKind};
use rot_core::fmt::clock;

pub const PLAYBACK: usize = 2;
pub const AUDIO: usize = 3;
pub const SUBTITLES: usize = 4;
pub const VIDEO: usize = 5;

pub const ASPECTS: [(&str, &str); 4] = [
    ("&Automatic", "-1"),
    ("&16:9", "16:9"),
    ("&4:3", "4:3"),
    ("&2.35:1", "2.35:1"),
];

pub const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

pub fn speed_label(s: f64) -> String {
    format!("{s}×")
}

pub fn bar(recent: &[String]) -> MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        file: vec![
            MenuItem::new("&Open…", "open"),
            MenuItem::new("Open &folder…", "open_folder"),
            MenuItem::new("Open &URL…", "open_url"),
            MenuItem::submenu("Open &recent", recent_menu(recent)),
            MenuItem::separator(),
            MenuItem::new("&Save queue as…", "save_queue"),
        ],
        view: vec![
            MenuItem::new("&Now playing", "page.now"),
            MenuItem::new("&Queue", "page.queue"),
            MenuItem::new("&Albums", "page.albums"),
            MenuItem::new("A&rtists", "page.artists"),
            MenuItem::new("&Tracks", "page.tracks"),
            MenuItem::new("&Genres", "page.genres"),
            MenuItem::separator(),
            MenuItem::new("&Fullscreen", "fullscreen"),
            MenuItem::new("&Picture in picture", "pip"),
            MenuItem::new("Re&scan library", "refresh"),
        ],
        menus: vec![
            ("&Playback".to_string(), playback(false, false, false)),
            ("&Audio".to_string(), audio(&Lists::default())),
            ("&Subtitles".to_string(), subtitles(&Lists::default(), true)),
            ("&Video".to_string(), video(0, false, true, &[], 0)),
        ],
        ..MenuSpec::default()
    })
}

pub fn recent_menu(recent: &[String]) -> Menu {
    let mut items: Vec<MenuItem> = recent
        .iter()
        .enumerate()
        .map(|(i, r)| {
            MenuItem::new(
                crate::models::file_title(r).replace('&', "&&"),
                format!("recent.{i}"),
            )
        })
        .collect();
    if items.is_empty() {
        items.push(MenuItem::new("(none)", "").disabled());
    } else {
        items.push(MenuItem::separator());
        items.push(MenuItem::new("&Clear", "recent.clear"));
    }
    Menu::new(items)
}

pub fn playback(repeat_one: bool, repeat_all: bool, shuffle: bool) -> Vec<MenuItem> {
    let speeds = SPEEDS
        .iter()
        .enumerate()
        .map(|(i, s)| MenuItem::new(speed_label(*s), format!("speed.{i}")))
        .collect();
    vec![
        MenuItem::new("&Play or pause", "play_pause"),
        MenuItem::new("&Stop", "stop"),
        MenuItem::new("Ne&xt", "next"),
        MenuItem::new("Pre&vious", "previous"),
        MenuItem::separator(),
        MenuItem::new("Seek &forward", "seek_forward"),
        MenuItem::new("Seek &back", "seek_back"),
        MenuItem::new("Next frame", "frame_step"),
        MenuItem::new("Previous frame", "frame_back"),
        MenuItem::separator(),
        MenuItem::submenu("S&peed", Menu::new(speeds)),
        MenuItem::new("&A-B loop", "ab_loop"),
        MenuItem::new("Repeat &one", "repeat_one").checkable(repeat_one),
        MenuItem::new("Repeat a&ll", "repeat_all").checkable(repeat_all),
        MenuItem::new("S&huffle", "shuffle").checkable(shuffle),
        MenuItem::separator(),
        MenuItem::new("&Mute", "mute"),
        MenuItem::new("Volume &up", "volume_up"),
        MenuItem::new("Volume &down", "volume_down"),
        MenuItem::separator(),
        MenuItem::new("&Screenshot", "screenshot"),
        MenuItem::new("Screenshot with s&ubtitles", "screenshot_subs"),
        MenuItem::new("&Clear queue", "clear_queue"),
        MenuItem::separator(),
        MenuItem::new("Play se&lected", "lib.play"),
        MenuItem::new("Add selected to &queue", "lib.enqueue"),
    ]
}

fn track_items(tracks: &[&Track], prefix: &str, off: bool, group: u16) -> Vec<MenuItem> {
    let mut v: Vec<MenuItem> = Vec::new();
    if off {
        let none = tracks.iter().all(|t| !t.selected);
        v.push(MenuItem::new("&Off", format!("{prefix}.off")).radio(group, none));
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
            "&Track",
            Menu::new(track_items(&of(lists, TrackKind::Audio), "audio", false, 1)),
        ),
        MenuItem::new("&Next track", "audio_next"),
        MenuItem::separator(),
        MenuItem::new("Delay +0.1 s", "audio_delay_up"),
        MenuItem::new("Delay -0.1 s", "audio_delay_down"),
    ]
}

pub fn subtitles(lists: &Lists, visible: bool) -> Vec<MenuItem> {
    vec![
        MenuItem::submenu(
            "&Track",
            Menu::new(track_items(&of(lists, TrackKind::Sub), "sub", true, 2)),
        ),
        MenuItem::new("&Next track", "subtitle_next"),
        MenuItem::new("&Load subtitle file…", "add_subtitle"),
        MenuItem::new("&Visible", "sub_visible").checkable(visible),
        MenuItem::separator(),
        MenuItem::new("Delay +0.1 s", "sub_delay_up"),
        MenuItem::new("Delay -0.1 s", "sub_delay_down"),
        MenuItem::new("&Larger", "sub_larger"),
        MenuItem::new("S&maller", "sub_smaller"),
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
        MenuItem::submenu("&Aspect ratio", Menu::new(aspects)),
        MenuItem::new("&Deinterlace", "deinterlace").checkable(deinterlace),
        MenuItem::new("&Rotate", "rotate"),
        MenuItem::new("&Equalizer…", "equalizer"),
        MenuItem::new("&Hardware decoding", "hwdec").checkable(hwdec),
        MenuItem::separator(),
        MenuItem::submenu("&Chapters", Menu::new(chapters(marks, current))),
        MenuItem::new("Next chapter", "chapter_next"),
        MenuItem::new("Previous chapter", "chapter_prev"),
    ]
}
