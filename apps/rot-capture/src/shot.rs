use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use rot_core::config::Loaded;
use rot_ui::standard;

use crate::config::{Config, SCHEMA};
use crate::deliver::{self, Out, Target as Dest};
use crate::desk::{self, Layout, Rect, Screen, Win};
use crate::grab::{Grabber, Pixels, Source};
use crate::overlay::{Mode, Model, Outcome, Picked, Picker, Purpose};
use crate::{ShotOpts, Target, flag};

#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Select,
    Area(Rect),
    Window(Option<u64>),
    Screen(Option<String>),
    All,
}

impl From<&Target> for Want {
    fn from(t: &Target) -> Want {
        if let Some(r) = t.region {
            Want::Area(r)
        } else if let Some(w) = t.window {
            Want::Window(Some(w))
        } else if let Some(s) = &t.screen {
            Want::Screen(Some(s.clone()))
        } else if t.all {
            Want::All
        } else {
            Want::Select
        }
    }
}

pub fn config() -> Loaded<Config> {
    let loaded = standard::load_blocking::<Config>(SCHEMA, &[]).unwrap_or_else(|e| {
        eprintln!("rot-capture: {e:#}");
        Loaded {
            value: Config::default(),
            problems: Vec::new(),
        }
    });
    for p in &loaded.problems {
        eprintln!("rot-capture: {p}");
    }
    loaded
}

pub fn wait(secs: u32) {
    if secs > 0 {
        rot_sys::cancel::CancelToken::new().wait_timeout(Duration::from_secs(u64::from(secs)));
    }
}

pub struct Grabbed {
    pub grabber: Grabber,
    pub layout: Layout,
    pub screens: Vec<Screen>,
}

pub fn grab_all(cursor: bool) -> Result<Grabbed> {
    let layout = std::thread::spawn(desk::layout);
    let mut grabber = Grabber::connect(true)?;
    let layout = layout
        .join()
        .map_err(|_| anyhow!("the rot-wm reader failed"))??;
    let sources: Vec<Source> = layout
        .heads
        .iter()
        .map(|h| Source::Screen(h.name.clone()))
        .collect();
    let shots = grabber.shoot(&sources, cursor)?;
    let screens = shots
        .into_iter()
        .filter_map(|(src, px)| {
            let Source::Screen(name) = src else {
                return None;
            };
            let head = layout.head(&name)?;
            Screen::new(name, head.area, px)
        })
        .collect::<Vec<_>>();
    if screens.is_empty() {
        bail!("no screen could be captured");
    }
    Ok(Grabbed {
        grabber,
        layout,
        screens,
    })
}

pub fn select(
    screens: &[Screen],
    windows: &[Win],
    purpose: Purpose,
    mode: Mode,
    loupe: bool,
) -> Result<Option<Outcome>> {
    rot_ui::check_display()?;
    let read = standard::Config::<Config>::start(SCHEMA, &[])?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let own = tokens.clone();
    let out = Rc::new(RefCell::new(None));
    let slot = out.clone();
    let model = Model::new(screens.to_vec(), windows.to_vec(), purpose, mode, loupe);
    rot_ui::run_multi(
        "Capture",
        "org.rot.Capture",
        &tokens,
        read,
        move |loaded, component| Picker::new(model, loaded, component, own, slot),
    )?;
    Ok(out.borrow_mut().take())
}

pub fn pixels_of(s: &Screen) -> Pixels {
    Pixels {
        width: s.image.width(),
        height: s.image.height(),
        rgba: s.image.data().to_vec(),
    }
}

pub fn window_pixels(g: &mut Grabber, screens: &[Screen], w: &Win, cursor: bool) -> Result<Pixels> {
    if let Some(id) = &w.identifier
        && let Ok(mut shots) = g.shoot(&[Source::Window(id.clone())], cursor)
        && let Some((_, px)) = shots.pop()
    {
        return Ok(px);
    }
    desk::compose(screens, w.area).context("the window is not on any screen")
}

pub fn resolve(g: &mut Grabbed, picked: &Picked, cursor: bool) -> Result<Pixels> {
    match picked {
        Picked::Area(r) => desk::compose(&g.screens, *r).context("the area is not on any screen"),
        Picked::Window(w) => window_pixels(&mut g.grabber, &g.screens, w, cursor),
        Picked::Screen(name) => g
            .screens
            .iter()
            .find(|s| s.name == *name)
            .map(pixels_of)
            .with_context(|| format!("there is no screen named {name}")),
        Picked::Color(_) => bail!("a colour is not a picture"),
    }
}

fn all_area(screens: &[Screen]) -> Option<Rect> {
    screens.iter().map(|s| s.area).reduce(|a, b| a.union(&b))
}

pub fn run(want: Want, o: &ShotOpts) -> Result<()> {
    let cfg = config().value;
    let s = &cfg.screenshot;
    wait(o.delay.unwrap_or(s.delay));
    let cursor = flag(o.cursor, o.no_cursor, s.cursor);
    let mut g = grab_all(cursor)?;
    let mut copy_only = false;
    let px = match &want {
        Want::Select => {
            let Some(outcome) = select(
                &g.screens,
                &g.layout.windows,
                Purpose::Shot,
                Mode::Region,
                s.loupe,
            )?
            else {
                return Ok(());
            };
            copy_only = outcome.copy_only;
            resolve(&mut g, &outcome.picked, cursor)?
        }
        Want::Area(r) => desk::compose(&g.screens, *r).context("the area is not on any screen")?,
        Want::Window(id) => {
            let w = match id {
                Some(id) => g.layout.window(*id),
                None => g.layout.focused_window(),
            }
            .cloned()
            .context("there is no such window")?;
            window_pixels(&mut g.grabber, &g.screens, &w, cursor)?
        }
        Want::Screen(name) => {
            let name = match name {
                Some(n) => n.clone(),
                None => g
                    .layout
                    .focused_head()
                    .map(|h| h.name.clone())
                    .context("there is no screen")?,
            };
            resolve(&mut g, &Picked::Screen(name), cursor)?
        }
        Want::All => {
            let area = all_area(&g.screens).context("there is no screen")?;
            desk::compose(&g.screens, area).context("there is no screen")?
        }
    };
    drop(g);
    let target = match &o.output {
        Some(p) if p.as_os_str() == "-" => Dest::Stdout,
        Some(p) => Dest::File(p.clone()),
        None if o.no_save || copy_only || !s.save => Dest::Nowhere,
        None => Dest::Folder {
            dir: s.dir(),
            pattern: s.filename.clone(),
        },
    };
    let stdout = target == Dest::Stdout;
    let out = Out {
        format: o.format.unwrap_or(s.format),
        quality: o.quality.unwrap_or(s.quality).clamp(1, 100),
        copy: copy_only || flag(o.copy, o.no_copy, s.copy),
        target,
    };
    let done = deliver::deliver(&px, &out)?;
    if stdout {
        return Ok(());
    }
    rot_core::cli::emit(o.json, &done, |d| {
        if let Some(p) = &d.path {
            println!("{}", p.display());
        }
    })?;
    if s.notify && !o.json {
        deliver::toast(&done.saved());
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct Colour {
    hex: String,
    r: u8,
    g: u8,
    b: u8,
}

pub fn pick_colour() -> Result<Option<[u8; 4]>> {
    let g = grab_all(false)?;
    let outcome = select(&g.screens, &[], Purpose::Pick, Mode::Region, true)?;
    Ok(match outcome.map(|o| o.picked) {
        Some(Picked::Color(c)) => Some(c),
        _ => None,
    })
}

pub fn pick(json: bool) -> Result<()> {
    let c = pick_colour()?.map(|[r, g, b, _]| Colour {
        hex: rot_ui::Rgba::rgb(r, g, b).hex(),
        r,
        g,
        b,
    });
    rot_core::cli::emit(json, &c, |c| {
        if let Some(c) = c {
            println!("{}", c.hex);
        }
    })
}

pub fn default_path(dir: PathBuf, pattern: &str, ext: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    deliver::free_name(&dir, &deliver::stamp(pattern), ext)
}
