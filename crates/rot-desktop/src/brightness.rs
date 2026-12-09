use rot_sys::fsutil::read_attr;
use zbus::Connection;

use crate::abus::{detach, uncached};

const ROOT: &str = "/sys/class/backlight";
const LOGIND: &str = "org.freedesktop.login1";
const SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
const I_SESSION: &str = "org.freedesktop.login1.Session";
const SUBSYSTEM: &str = "backlight";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlight {
    pub name: String,
    pub value: u32,
    pub max: u32,
}

impl Backlight {
    pub fn percent(&self) -> u8 {
        if self.max == 0 {
            return 0;
        }
        let p = (u64::from(self.value) * 100 + u64::from(self.max) / 2) / u64::from(self.max);
        u8::try_from(p.min(100)).unwrap_or(100)
    }

    pub fn value_at(&self, percent: u8) -> u32 {
        let v = (u64::from(self.max) * u64::from(percent.min(100)) + 50) / 100;
        u32::try_from(v).unwrap_or(self.max)
    }

    pub fn target(&self, delta: i32, floor: u8) -> u32 {
        let floor_value = self.value_at(floor).max(1);
        let want = i64::from(self.value_at(
            u8::try_from((i32::from(self.percent()) + delta).clamp(0, 100)).unwrap_or(0),
        ));
        let moved = if delta > 0 && want <= i64::from(self.value) {
            i64::from(self.value) + 1
        } else if delta < 0 && want >= i64::from(self.value) {
            i64::from(self.value) - 1
        } else {
            want
        };
        u32::try_from(moved.clamp(i64::from(floor_value), i64::from(self.max)))
            .unwrap_or(floor_value)
    }
}

pub fn read() -> Option<Backlight> {
    std::fs::read_dir(ROOT)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let max: u32 = read_attr(dir.join("max_brightness"))?.parse().ok()?;
            let value: u32 = read_attr(dir.join("brightness"))?.parse().ok()?;
            (max > 0).then(|| Backlight {
                name: e.file_name().to_string_lossy().into_owned(),
                value,
                max,
            })
        })
        .max_by_key(|b| b.max)
}

pub fn set(
    conn: &Connection,
    program: &'static str,
    name: String,
    value: u32,
    done: impl FnOnce() + Send + 'static,
) {
    let c = conn.clone();
    detach(conn, program, "set brightness", async move {
        let r = async {
            let p = uncached(&c, LOGIND, SESSION_PATH, I_SESSION)
                .await
                .map_err(|e| e.to_string())?;
            p.call_method("SetBrightness", &(SUBSYSTEM, name.as_str(), value))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        .await;
        done();
        r
    });
}
