use std::collections::HashSet;
use std::time::Duration;

use smithay::output::Output;
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing::debug;

use crate::action::Magnify;
use crate::state::Rot;
use rot_core::locale::{CivilDate, system_zone};
use rot_wm::config::{NightLight, NightSchedule, parse_clock};

const TICK: Duration = Duration::from_secs(30);

const SNAP: f64 = 1.01;

const NEUTRAL: u32 = 6500;

const ZENITH_DEG: f64 = 90.833;

enum Sun {
    Up,
    Down,
    Events { rise: i64, set: i64 },
}

fn sun(date: CivilDate, lat: f64, lon: f64) -> Sun {
    let gamma = std::f64::consts::TAU / 365.0 * (f64::from(date.ordinal()) - 1.0);
    let eqtime = 229.18
        * (0.000_075 + 0.001_868 * gamma.cos()
            - 0.032_077 * gamma.sin()
            - 0.014_615 * (2.0 * gamma).cos()
            - 0.040_849 * (2.0 * gamma).sin());
    let decl = 0.006_918 - 0.399_912 * gamma.cos() + 0.070_257 * gamma.sin()
        - 0.006_758 * (2.0 * gamma).cos()
        + 0.000_907 * (2.0 * gamma).sin()
        - 0.002_697 * (3.0 * gamma).cos()
        + 0.001_48 * (3.0 * gamma).sin();
    let lat = lat.to_radians();
    let cos_ha =
        (ZENITH_DEG.to_radians().cos() - lat.sin() * decl.sin()) / (lat.cos() * decl.cos());
    if cos_ha > 1.0 {
        return Sun::Down;
    }
    if cos_ha < -1.0 {
        return Sun::Up;
    }
    let ha = cos_ha.acos().to_degrees();
    let at = |minutes: f64| date.days() * 86_400 + (minutes * 60.0) as i64;
    Sun::Events {
        rise: at(720.0 - 4.0 * (lon + ha) - eqtime),
        set: at(720.0 - 4.0 * (lon - ha) - eqtime),
    }
}

fn windows(cfg: &NightLight, today: CivilDate) -> Result<Vec<(i64, i64)>, f64> {
    let tz = system_zone();
    let mut out = Vec::new();
    for back in [1, 0] {
        let day = today.add_days(-back);
        match cfg.schedule {
            NightSchedule::Fixed => {
                let (Some(s), Some(e)) = (parse_clock(&cfg.start), parse_clock(&cfg.end)) else {
                    return Err(0.0);
                };
                if s == e {
                    return Err(0.0);
                }
                let end_day = if e > s { day } else { day.add_days(1) };
                let at = |d: CivilDate, m: u32| {
                    d.at_unix(
                        u8::try_from(m / 60).ok()?,
                        u8::try_from(m % 60).ok()?,
                        0,
                        &tz,
                    )
                };
                if let (Some(a), Some(b)) = (at(day, s), at(end_day, e)) {
                    out.push((a, b));
                }
            }
            NightSchedule::Sun => {
                match (
                    sun(day, cfg.latitude, cfg.longitude),
                    sun(day.add_days(1), cfg.latitude, cfg.longitude),
                ) {
                    (Sun::Events { set, .. }, Sun::Events { rise, .. }) => out.push((set, rise)),
                    (Sun::Down, _) | (_, Sun::Down) if back == 0 => return Err(1.0),
                    (Sun::Up, _) | (_, Sun::Up) if back == 0 => return Err(0.0),
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

fn intensity(cfg: &NightLight, now: i64) -> f64 {
    let ramp = f64::from(cfg.transition) * 60.0;
    let windows = match windows(cfg, CivilDate::today()) {
        Ok(w) => w,
        Err(fixed) => return fixed,
    };
    let part = |from: f64| {
        if ramp <= 0.0 {
            1.0
        } else {
            (from / ramp).clamp(0.0, 1.0)
        }
    };
    windows
        .iter()
        .filter(|(s, e)| now >= *s && now <= *e)
        .map(|(s, e)| part((now - s) as f64).min(part((e - now) as f64)))
        .fold(0.0, f64::max)
}

fn kelvin(cfg: &NightLight, now: i64) -> u32 {
    let night = cfg.temperature.clamp(1000, NEUTRAL);
    let t = intensity(cfg, now);
    NEUTRAL - (t * f64::from(NEUTRAL - night)) as u32
}

fn rgb(kelvin: u32) -> [f64; 3] {
    let t = f64::from(kelvin.clamp(1000, 40_000)) / 100.0;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [r, g, b].map(|c| c.clamp(0.0, 255.0))
}

fn white_point(kelvin: u32) -> [f64; 3] {
    let reference = rgb(NEUTRAL);
    let target = rgb(kelvin);
    let mut out = [1.0; 3];
    for ((o, r), t) in out.iter_mut().zip(reference).zip(target) {
        *o = (t / r.max(1.0)).clamp(0.0, 1.0);
    }
    out
}

fn ramp(size: usize, white: [f64; 3]) -> Vec<u16> {
    let top = size.saturating_sub(1).max(1) as f64;
    white
        .iter()
        .flat_map(|w| {
            (0..size).map(move |i| {
                let level = if size <= 1 { 1.0 } else { i as f64 / top };
                (level * w * f64::from(u16::MAX)) as u16
            })
        })
        .collect()
}

#[derive(Default)]
pub struct Night {
    timer: Option<RegistrationToken>,
    applied: HashSet<String>,
}

impl Rot {
    pub fn reset_night_light(&mut self) {
        if let Some(t) = self.c.night.timer.take() {
            self.c.handle.remove(t);
        }
        if !self.c.config.raw.night_light.enable {
            self.apply_night(None);
            return;
        }
        self.c.night.timer = self
            .c
            .handle
            .insert_source(Timer::immediate(), |_, _, rot| {
                let cfg = &rot.c.config.raw.night_light;
                let kelvin = kelvin(cfg, rot_core::fmt::now());
                rot.apply_night(Some(kelvin));
                TimeoutAction::ToDuration(TICK)
            })
            .ok();
    }

    fn apply_night(&mut self, kelvin: Option<u32>) {
        let warm = kelvin.filter(|k| *k < NEUTRAL);
        let outputs: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
        for output in outputs {
            let name = output.name();
            if self.c.gamma.controlled(&output) {
                self.c.night.applied.remove(&name);
                continue;
            }
            let ramp = match warm {
                Some(k) => {
                    let size = crate::backend::udev::gamma_size(self, &output) as usize;
                    if size == 0 {
                        continue;
                    }
                    Some(ramp(size, white_point(k)))
                }
                None if self.c.night.applied.contains(&name) => None,
                None => continue,
            };
            let on = ramp.is_some();
            match crate::backend::udev::set_gamma(self, &output, ramp) {
                Ok(()) if on => {
                    self.c.night.applied.insert(name);
                }
                Ok(()) => {
                    self.c.night.applied.remove(&name);
                }
                Err(e) => debug!(output = %name, "night light: {e}"),
            }
        }
    }

    pub fn magnify(&mut self, m: Magnify) {
        let a = &self.c.config.raw.accessibility;
        let next = match m {
            Magnify::In => (self.c.zoom * a.magnifier_step).min(a.magnifier_max),
            Magnify::Out => self.c.zoom / a.magnifier_step,
            Magnify::Reset => 1.0,
        };
        self.c.zoom = if next < SNAP { 1.0 } else { next };
        self.queue_redraw_all();
    }
}
