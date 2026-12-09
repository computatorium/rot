//! The C library's `LC_TIME` data and `strftime_l`. `rot_core::locale` is
//! the one caller.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::ffi::{CStr, CString};

/// glibc's `_NL_TIME_FIRST_WEEKDAY` and `_NL_TIME_WEEK_1STDAY` (not in the
/// `libc` crate): item 104 and 102 of `LC_TIME`.
const NL_TIME_FIRST_WEEKDAY: libc::nl_item = 0x2_0000 + 104;
const NL_TIME_WEEK_1STDAY: libc::nl_item = 0x2_0000 + 102;

/// A string of the locale's `LC_TIME` data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// Month name, 0 = January.
    Month(u8),
    MonthShort(u8),
    /// Weekday name, 0 = Sunday.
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

/// A loaded locale's `LC_TIME` category, freed on drop.
pub struct TimeLocale(libc::locale_t);

impl TimeLocale {
    /// Load `name` (`de_DE.UTF-8`; "" is the environment's); `None` when the
    /// system has no such locale.
    pub fn load(name: &str) -> Option<TimeLocale> {
        let c = CString::new(name).ok()?;
        // SAFETY: `c` is a valid C string.
        let loc = unsafe { libc::newlocale(1 << libc::LC_TIME, c.as_ptr(), std::ptr::null_mut()) };
        // Not `then_some`: a null locale must not be dropped.
        (!loc.is_null()).then(|| TimeLocale(loc))
    }

    /// One string of the locale; `None` when it is not valid UTF-8.
    pub fn langinfo(&self, item: Item) -> Option<String> {
        // SAFETY: `self.0` is a live locale object; nl_langinfo_l returns a
        // NUL-terminated string owned by it (valid until freelocale).
        let p = unsafe { libc::nl_langinfo_l(item.nl(), self.0) };
        if p.is_null() {
            return None;
        }
        // SAFETY: non-null and NUL-terminated, as above; copied at once.
        let s = unsafe { CStr::from_ptr(p) }.to_str().ok()?;
        Some(s.to_owned())
    }

    /// glibc's `first_weekday` (1 = Sunday) and `week_1stday` (19971130 = a
    /// Sunday, 19971201 = a Monday) of the locale.
    pub fn week_info(&self) -> (i64, i64) {
        // SAFETY: as in `langinfo`. FIRST_WEEKDAY points at one byte;
        // WEEK_1STDAY's "pointer" is the number itself.
        let (fw, w1) = unsafe {
            (
                libc::nl_langinfo_l(NL_TIME_FIRST_WEEKDAY, self.0),
                libc::nl_langinfo_l(NL_TIME_WEEK_1STDAY, self.0),
            )
        };
        let fw = if fw.is_null() {
            0
        } else {
            // SAFETY: non-null, points at a readable byte.
            i64::from(unsafe { *fw.cast::<u8>() })
        };
        // glibc builds the "pointer" from a 32-bit word: the upper half of a
        // 64-bit pointer is whatever was in the register.
        (fw, i64::from(w1 as usize as u32))
    }
}

impl Drop for TimeLocale {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from newlocale and is not used afterwards.
        unsafe { libc::freelocale(self.0) };
    }
}

/// A broken-down time for [`strftime_l`].
pub struct Tm<'a> {
    pub year: i32,
    /// 1 = January.
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    /// 0 = Sunday.
    pub weekday: i32,
    /// 1 = January 1st.
    pub day_of_year: i32,
    /// Zone abbreviation.
    pub zone: &'a str,
}

/// glibc's own `strftime_l` for `pattern`, in the named locale (all
/// categories); `None` when the system has no such locale or the result does
/// not fit 512 bytes or is not UTF-8.
pub fn strftime_l(locale: &str, pattern: &str, t: &Tm<'_>) -> Option<String> {
    let name = CString::new(locale).ok()?;
    let fmt = CString::new(pattern).ok()?;
    let zone = CString::new(t.zone).ok()?;
    // SAFETY: `name` is a valid C string; the locale object is freed below.
    let loc = unsafe { libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut()) };
    if loc.is_null() {
        return None;
    }
    // SAFETY: `tm` is plain data; every field glibc reads is set below.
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
    // SAFETY: `buf` is valid for its length, `fmt` and `zone` are C strings
    // that outlive the call, `loc` is a live locale object.
    let n = unsafe { libc::strftime_l(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr(), &tm, loc) };
    // SAFETY: `loc` came from newlocale.
    unsafe { libc::freelocale(loc) };
    String::from_utf8(buf.get(..n)?.to_vec()).ok()
}
