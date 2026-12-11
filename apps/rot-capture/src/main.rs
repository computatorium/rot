#![forbid(unsafe_code)]
mod config;
mod countdown;
mod deliver;
mod desk;
mod encode;
mod grab;
mod overlay;
mod portal;
mod record;
mod shot;
mod tray;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use crate::config::{AudioCodec, Container, Encoder, ImageFormat, Quality, VideoCodec};
use crate::desk::Rect;

const PROGRAM: &str = "rot-capture";

#[derive(Parser)]
#[command(
    name = "rot-capture",
    version,
    about = "Take screenshots and record the screen",
    after_help = "Examples:
  rot-capture region
  rot-capture shot --region \"0,0 800x600\" --format webp -o shot.webp
  rot-capture shot --screen DP-1 --json
  rot-capture record --screen DP-1 --system-audio
  rot-capture stop"
)]
struct Cli {
    #[command(subcommand)]
    verb: Verb,
}

#[derive(Subcommand)]
enum Verb {
    /// Choose an area or a window on the frozen screen and capture it
    Region(ShotOpts),
    /// Capture the focused window
    Window(ShotOpts),
    /// Capture the focused screen
    Output(ShotOpts),
    /// Capture every screen as one picture
    All(ShotOpts),
    /// Capture an area, a window or a screen given on the command line
    Shot {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        opts: ShotOpts,
    },
    /// Start recording the screen, or stop the recording that is running
    Record(RecordOpts),
    /// Stop the running recording and save it
    Stop,
    /// Pause the running recording
    Pause,
    /// Resume the paused recording
    Resume,
    /// Pick a colour from the screen and print it
    Pick {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Serve the xdg-desktop-portal Screenshot backend (D-Bus starts it)
    Portal,
}

#[derive(Args, Clone, Debug, Default)]
#[group(multiple = false)]
pub struct Target {
    /// Capture this area of the desktop, in logical pixels
    #[arg(long, value_name = "X,Y WxH", value_parser = parse_rect)]
    pub region: Option<Rect>,
    /// Capture the window with this rot-wm id
    #[arg(long, value_name = "ID")]
    pub window: Option<u64>,
    /// Capture the screen with this name
    #[arg(long, value_name = "NAME")]
    pub screen: Option<String>,
    /// Capture every screen
    #[arg(long)]
    pub all: bool,
}

#[derive(Args, Clone, Debug, Default)]
pub struct ShotOpts {
    /// Wait this many seconds first [default: screenshot.delay]
    #[arg(long, value_name = "SECS")]
    pub delay: Option<u32>,
    /// Draw the pointer into the picture
    #[arg(long, conflicts_with = "no_cursor")]
    pub cursor: bool,
    /// Leave the pointer out
    #[arg(long)]
    pub no_cursor: bool,
    /// Image format [default: screenshot.format]
    #[arg(long, value_enum)]
    pub format: Option<ImageFormat>,
    /// Quality of JPEG, AVIF and HEIC [default: screenshot.quality]
    #[arg(long, value_name = "1-100", value_parser = clap::value_parser!(u8).range(1..=100))]
    pub quality: Option<u8>,
    /// Write the picture to FILE, or to standard output with -
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Put the picture on the clipboard
    #[arg(long, conflicts_with = "no_copy")]
    pub copy: bool,
    /// Do not touch the clipboard
    #[arg(long)]
    pub no_copy: bool,
    /// Do not save to the screenshot folder
    #[arg(long)]
    pub no_save: bool,
    /// Print JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Default)]
pub struct RecordOpts {
    #[command(flatten)]
    pub target: Target,
    /// File format [default: recording.container]
    #[arg(long, value_enum)]
    pub container: Option<Container>,
    /// Video codec [default: recording.video_codec]
    #[arg(long, value_enum)]
    pub video_codec: Option<VideoCodec>,
    /// Audio codec [default: recording.audio_codec]
    #[arg(long, value_enum)]
    pub audio_codec: Option<AudioCodec>,
    /// Frames per second [default: recording.frame_rate]
    #[arg(long, value_name = "FPS", value_parser = clap::value_parser!(u32).range(1..=120))]
    pub fps: Option<u32>,
    /// Quality [default: recording.quality]
    #[arg(long, value_enum)]
    pub quality: Option<Quality>,
    /// Encoder [default: recording.encoder]
    #[arg(long, value_enum)]
    pub encoder: Option<Encoder>,
    /// Record system sound
    #[arg(long, conflicts_with = "no_system_audio")]
    pub system_audio: bool,
    /// Do not record system sound
    #[arg(long)]
    pub no_system_audio: bool,
    /// Record the microphone
    #[arg(long, conflicts_with = "no_microphone")]
    pub microphone: bool,
    /// Do not record the microphone
    #[arg(long)]
    pub no_microphone: bool,
    /// Draw the pointer
    #[arg(long, conflicts_with = "no_cursor")]
    pub cursor: bool,
    /// Leave the pointer out
    #[arg(long)]
    pub no_cursor: bool,
    /// Count down this many seconds first [default: recording.countdown]
    #[arg(long, value_name = "SECS")]
    pub countdown: Option<u32>,
    /// Write the recording to FILE
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Print JSON when the recording is saved
    #[arg(long)]
    pub json: bool,
}

fn parse_rect(s: &str) -> Result<Rect, String> {
    Rect::parse(s).ok_or_else(|| format!("expected \"X,Y WxH\" such as \"0,0 800x600\", not {s:?}"))
}

pub fn flag(on: bool, off: bool, default: bool) -> bool {
    if on {
        true
    } else if off {
        false
    } else {
        default
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let usage = e.use_stderr();
            let _ = e.print();
            return if usage {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let result = match cli.verb {
        Verb::Region(o) => shot::run(shot::Want::Select, &o),
        Verb::Window(o) => shot::run(shot::Want::Window(None), &o),
        Verb::Output(o) => shot::run(shot::Want::Screen(None), &o),
        Verb::All(o) => shot::run(shot::Want::All, &o),
        Verb::Shot { target, opts } => shot::run(shot::Want::from(&target), &opts),
        Verb::Record(o) => record::run(&o),
        Verb::Stop => record::control(record::Control::Stop),
        Verb::Pause => record::control(record::Control::Pause),
        Verb::Resume => record::control(record::Control::Resume),
        Verb::Pick { json } => shot::pick(json),
        Verb::Portal => portal::serve(),
    };
    rot_core::cli::finish(PROGRAM, result)
}
