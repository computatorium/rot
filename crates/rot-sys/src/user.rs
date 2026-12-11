use std::ffi::CStr;

pub fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

pub fn euid() -> u32 {
    rustix::process::geteuid().as_raw()
}

const BUF: usize = 16 * 1024;

#[allow(
    unsafe_code,
    reason = "getpwuid_r has no safe wrapper; the entry points into buf, read before buf drops"
)]
pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; BUF];

    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();

    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() {
        return None;
    }

    Some(
        unsafe { CStr::from_ptr(pw.pw_name) }
            .to_string_lossy()
            .into_owned(),
    )
}

#[allow(
    unsafe_code,
    reason = "getgrgid_r has no safe wrapper; the entry points into buf, read before buf drops"
)]
pub fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; BUF];

    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::group = std::ptr::null_mut();

    let r = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() {
        return None;
    }

    Some(
        unsafe { CStr::from_ptr(gr.gr_name) }
            .to_string_lossy()
            .into_owned(),
    )
}
