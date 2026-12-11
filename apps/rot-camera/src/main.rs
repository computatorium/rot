#![forbid(unsafe_code)]
mod app;
mod camera;
mod config;
mod decode;
mod filters;
mod glyphs;
mod overlay;
mod rail;
mod shots;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use rot_capture::deliver::Target;
use rot_capture::media::ImageFormat;
use rot_sys::v4l2;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};
use serde::Serialize;

use crate::config::{Config, Resolution};
use crate::filters::{FILTERS, Filter};
use crate::glyphs::Typeface;

const PROGRAM: &str = "rot-camera";

#[derive(Parser)]
#[command(
    name = "rot-camera",
    about = "A photo booth with live filters",
    after_help = "Examples:
  rot-camera
  rot-camera list --json
  rot-camera filters
  rot-camera shot --filter noir -o me.jpg
  rot-camera shot --device /dev/video2 --size 1280x720 --json"
)]
struct Cli {
    #[command(subcommand)]
    verb: Option<Verb>,
}

#[derive(Subcommand)]
enum Verb {
    /// List the cameras
    List {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// List the filters
    Filters {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Take one photo without opening the window
    Shot(ShotOpts),
}

#[derive(Args, Clone, Debug, Default)]
struct ShotOpts {
    /// Camera device file [default: camera.device, then the first camera]
    #[arg(long, value_name = "DEVICE")]
    device: Option<PathBuf>,
    /// Filter name, see rot-camera filters [default: camera.filter]
    #[arg(long, value_name = "NAME")]
    filter: Option<String>,
    /// Filter strength [default: camera.strength]
    #[arg(long, value_name = "0-100", value_parser = clap::value_parser!(u8).range(0..=100))]
    strength: Option<u8>,
    /// Picture size such as 1280x720, or auto [default: camera.resolution]
    #[arg(long, value_name = "WxH")]
    size: Option<String>,
    /// Do not mirror the picture
    #[arg(long, conflicts_with = "mirror")]
    no_mirror: bool,
    /// Mirror the picture
    #[arg(long)]
    mirror: bool,
    /// Image format [default: shot.format]
    #[arg(long, value_enum)]
    format: Option<ImageFormat>,
    /// Quality of JPEG, WebP, AVIF and HEIC [default: shot.quality]
    #[arg(long, value_name = "1-100", value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// Write the photo to FILE, or to standard output with -
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct CameraRow {
    device: PathBuf,
    name: String,
    bus: String,
}

#[derive(Serialize)]
struct FilterRow {
    id: &'static str,
    name: &'static str,
    group: &'static str,
    strength: bool,
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    let args = std::iter::once(std::ffi::OsString::from(PROGRAM)).chain(argv.rest.clone());
    let cli = match Cli::try_parse_from(args) {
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
        None => window(argv.preferences),
        Some(Verb::List { json }) => list(json),
        Some(Verb::Filters { json }) => filters(json),
        Some(Verb::Shot(o)) => shot(&o),
    };
    rot_core::cli::finish(PROGRAM, result)
}

fn window(preferences: Option<Option<String>>) -> Result<()> {
    config::verify_schema()?;
    let read = standard::Config::<Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Camera", "org.rot.Camera", WindowSize::Wide),
            app::CameraApp::build(ui, loaded, component, preferences),
        )
    })?;
    Ok(())
}

fn list(json: bool) -> Result<()> {
    let rows: Vec<CameraRow> = v4l2::list()
        .cameras
        .into_iter()
        .map(|c| CameraRow {
            device: c.path,
            name: c.name,
            bus: c.bus,
        })
        .collect();
    rot_core::cli::emit(json, &rows, |rows| {
        if rows.is_empty() {
            println!("No camera found.");
        }
        for r in rows {
            println!("{}  {}  ({})", r.device.display(), r.name, r.bus);
        }
    })
}

fn filters(json: bool) -> Result<()> {
    let rows: Vec<FilterRow> = FILTERS
        .iter()
        .map(|f| FilterRow {
            id: f.id,
            name: f.name,
            group: f.group.name(),
            strength: f.adjustable,
        })
        .collect();
    rot_core::cli::emit(json, &rows, |rows| {
        for r in rows {
            println!("{:<10} {:<12} {}", r.id, r.name, r.group);
        }
    })
}

fn shot(o: &ShotOpts) -> Result<()> {
    let cfg = standard::load_blocking::<Config>(config::SCHEMA, &[])?.value;
    let device = match &o.device {
        Some(d) => d.clone(),
        None => {
            let cameras = v4l2::list().cameras;
            let wanted = cfg.camera.device.as_str();
            let found = cameras
                .iter()
                .find(|c| !wanted.is_empty() && c.path.to_string_lossy() == wanted)
                .or_else(|| cameras.first());
            match found {
                Some(c) => c.path.clone(),
                None => bail!("no camera found; plug in a webcam and try rot-camera list"),
            }
        }
    };
    let pick = match &o.filter {
        Some(name) if name.eq_ignore_ascii_case("none") => None,
        Some(name) => match Filter::find(name) {
            Some(f) => Some(f),
            None => bail!("there is no filter named {name:?}; see rot-camera filters"),
        },
        None => cfg.camera.filter.0,
    };
    let resolution = o
        .size
        .as_deref()
        .map_or(cfg.camera.resolution, Resolution::parse);
    let mirror = if o.mirror {
        true
    } else if o.no_mirror {
        false
    } else {
        cfg.camera.mirror
    };
    let look = camera::Look {
        filter: pick,
        strength: f32::from(o.strength.unwrap_or(cfg.camera.strength).min(100)) / 100.0,
        mirror,
    };
    eprintln!("Using the camera {}; it stays on until the photo is taken.", device.display());
    let still = camera::grab_still(&device, resolution.want(), mirror)?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let face = Typeface::new(
        rot_ui::TextStyle::mono(&tokens.typography),
        tokens.colors.text,
    );
    let developed = shots::develop(&still, &look, &face);
    let mut settings = cfg.shot.clone();
    if let Some(f) = o.format {
        settings.format = f;
    }
    if let Some(q) = o.quality {
        settings.quality = q;
    }
    let to_stdout = o.output.as_deref().is_some_and(|p| p.as_os_str() == "-");
    let target = match &o.output {
        Some(_) if to_stdout => Target::Stdout,
        Some(p) => Target::File(p.clone()),
        None => shots::folder(&settings),
    };
    let done = shots::save(developed, &settings, target)?;
    if to_stdout {
        return Ok(());
    }
    rot_core::cli::emit(o.json, &done, |d| {
        if let Some(p) = &d.path {
            println!("{}", p.display());
        }
    })
}
