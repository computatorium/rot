#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::ffi::{CStr, CString};

const NL_TIME_FIRST_WEEKDAY: libc::nl_item = 0x2_0000 + 104;
const NL_TIME_WEEK_1STDAY: libc::nl_item = 0x2_0000 + 102;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Month(u8),
    MonthShort(u8),

    Day(u8),
    DayShort(u8),
    DateFormat,
    TimeFormat,
    Time12Format,
    DateTimeFormat,
    Am,
    Pm,
}

impl Item {
    fn nl(self) -> libc::nl_item {
        match self {
            Item::Month(i) => libc::MON_1 + libc::nl_item::from(i),
            Item::MonthShort(i) => libc::ABMON_1 + libc::nl_item::from(i),
            Item::Day(i) => libc::DAY_1 + libc::nl_item::from(i),
            Item::DayShort(i) => libc::ABDAY_1 + libc::nl_item::from(i),
            Item::DateFormat => libc::D_FMT,
            Item::TimeFormat => libc::T_FMT,
            Item::Time12Format => libc::T_FMT_AMPM,
            Item::DateTimeFormat => libc::D_T_FMT,
            Item::Am => libc::AM_STR,
            Item::Pm => libc::PM_STR,
        }
    }
}

pub struct TimeLocale(libc::locale_t);

impl TimeLocale {
    pub fn load(name: &str) -> Option<TimeLocale> {
        let c = CString::new(name).ok()?;

        let loc = unsafe { libc::newlocale(1 << libc::LC_TIME, c.as_ptr(), std::ptr::null_mut()) };

        (!loc.is_null()).then(|| TimeLocale(loc))
    }

    pub fn langinfo(&self, item: Item) -> Option<String> {
        let p = unsafe { libc::nl_langinfo_l(item.nl(), self.0) };
        if p.is_null() {
            return None;
        }

        let s = unsafe { CStr::from_ptr(p) }.to_str().ok()?;
        Some(s.to_owned())
    }

    pub fn week_info(&self) -> (i64, i64) {
        let (fw, w1) = unsafe {
            (
                libc::nl_langinfo_l(NL_TIME_FIRST_WEEKDAY, self.0),
                libc::nl_langinfo_l(NL_TIME_WEEK_1STDAY, self.0),
            )
        };
        let fw = if fw.is_null() {
            0
        } else {
            i64::from(unsafe { *fw.cast::<u8>() })
        };

        (fw, i64::from(w1 as usize as u32))
    }
}

impl Drop for TimeLocale {
    fn drop(&mut self) {
        unsafe { libc::freelocale(self.0) };
    }
}

pub struct Tm<'a> {
    pub year: i32,

    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,

    pub weekday: i32,

    pub day_of_year: i32,

    pub zone: &'a str,
}

pub fn strftime_l(locale: &str, pattern: &str, t: &Tm<'_>) -> Option<String> {
    let name = CString::new(locale).ok()?;
    let fmt = CString::new(pattern).ok()?;
    let zone = CString::new(t.zone).ok()?;

    let loc = unsafe { libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut()) };
    if loc.is_null() {
        return None;
    }

    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = t.year - 1900;
    tm.tm_mon = t.month - 1;
    tm.tm_mday = t.day;
    tm.tm_hour = t.hour;
    tm.tm_min = t.minute;
    tm.tm_sec = t.second;
    tm.tm_wday = t.weekday;
    tm.tm_yday = t.day_of_year - 1;
    tm.tm_zone = zone.as_ptr();
    let mut buf = [0u8; 512];

    let n = unsafe { libc::strftime_l(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr(), &tm, loc) };

    unsafe { libc::freelocale(loc) };
    String::from_utf8(buf.get(..n)?.to_vec()).ok()
}
