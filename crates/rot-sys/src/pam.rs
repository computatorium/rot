#![allow(unsafe_code, reason = "libpam calls behind this module's safe API")]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fmt;

use crate::secret::Secret;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = unsafe extern "C" fn(
    c_int,
    *mut *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

#[repr(C)]
struct PamHandle {
    _private: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        pamh: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_authenticate(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_setcred(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut PamHandle, status: c_int) -> c_int;
    fn pam_strerror(pamh: *mut PamHandle, errnum: c_int) -> *const c_char;
}

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
const PAM_BUF_ERR: c_int = 5;
const PAM_PERM_DENIED: c_int = 6;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CRED_INSUFFICIENT: c_int = 8;
const PAM_AUTHINFO_UNAVAIL: c_int = 9;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_NEW_AUTHTOK_REQD: c_int = 12;
const PAM_ACCT_EXPIRED: c_int = 13;
const PAM_CONV_ERR: c_int = 19;
const PAM_REFRESH_CRED: c_int = 0x0010;
const PAM_DISALLOW_NULL_AUTHTOK: c_int = 0x0001;
const MAX_MESSAGES: c_int = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt<'a> {
    Secret(&'a str),
    Visible(&'a str),
    Info(&'a str),
    Error(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Denied,
    Refused,
    Unavailable,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: Kind,
    pub message: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

type Answer<'a> = &'a mut dyn FnMut(Prompt<'_>) -> Option<Secret>;

fn failure(kind: Kind, message: impl Into<String>) -> Failure {
    Failure {
        kind,
        message: message.into(),
    }
}

fn kind_of(code: c_int) -> Kind {
    match code {
        PAM_AUTH_ERR | PAM_MAXTRIES | PAM_USER_UNKNOWN | PAM_CRED_INSUFFICIENT => Kind::Denied,
        PAM_PERM_DENIED | PAM_ACCT_EXPIRED => Kind::Refused,
        PAM_AUTHINFO_UNAVAIL => Kind::Unavailable,
        _ => Kind::Error,
    }
}

fn malloc_copy(bytes: &[u8]) -> *mut c_char {
    let p = unsafe { libc::calloc(bytes.len() + 1, 1) }.cast::<u8>();
    if !p.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len()) };
    }
    p.cast()
}

unsafe fn free_responses(resp: *mut PamResponse, n: usize) {
    for i in 0..n {
        let r = unsafe { &mut *resp.add(i) };
        if !r.resp.is_null() {
            let len = unsafe { libc::strlen(r.resp) };
            crate::secret::wipe_bytes(unsafe {
                std::slice::from_raw_parts_mut(r.resp.cast(), len)
            });
            unsafe { libc::free(r.resp.cast()) };
        }
    }
    unsafe { libc::free(resp.cast()) };
}

unsafe extern "C" fn converse(
    num: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if num <= 0 || num > MAX_MESSAGES || msg.is_null() || resp.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }
    let n = num as usize;
    let out = unsafe { libc::calloc(n, std::mem::size_of::<PamResponse>()) }.cast::<PamResponse>();
    if out.is_null() {
        return PAM_BUF_ERR;
    }
    let answer = unsafe { &mut *data.cast::<Answer<'_>>() };
    for i in 0..n {
        let m = unsafe { *msg.add(i) };
        if m.is_null() {
            unsafe { free_responses(out, n) };
            return PAM_CONV_ERR;
        }
        let m = unsafe { &*m };
        let text = if m.msg.is_null() {
            std::borrow::Cow::Borrowed("")
        } else {
            unsafe { CStr::from_ptr(m.msg) }.to_string_lossy()
        };
        let prompt = match m.msg_style {
            PAM_PROMPT_ECHO_OFF => Prompt::Secret(&text),
            PAM_PROMPT_ECHO_ON => Prompt::Visible(&text),
            PAM_ERROR_MSG => Prompt::Error(&text),
            PAM_TEXT_INFO => Prompt::Info(&text),
            _ => {
                unsafe { free_responses(out, n) };
                return PAM_CONV_ERR;
            }
        };
        let asks = matches!(prompt, Prompt::Secret(_) | Prompt::Visible(_));
        match (answer(prompt), asks) {
            (Some(secret), true) if secret.expose().as_bytes().contains(&0) => {
                unsafe { free_responses(out, n) };
                return PAM_CONV_ERR;
            }
            (Some(secret), true) => {
                let p = malloc_copy(secret.expose().as_bytes());
                if p.is_null() {
                    unsafe { free_responses(out, n) };
                    return PAM_BUF_ERR;
                }
                unsafe { (*out.add(i)).resp = p };
            }
            (None, true) => {
                unsafe { free_responses(out, n) };
                return PAM_CONV_ERR;
            }
            (_, false) => {}
        }
    }
    unsafe { *resp = out };
    PAM_SUCCESS
}

fn message_of(pamh: *mut PamHandle, code: c_int) -> String {
    let p = unsafe { pam_strerror(pamh, code) };
    if p.is_null() {
        format!("PAM error {code}")
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

pub fn authenticate(
    service: &str,
    user: &str,
    mut answer: impl FnMut(Prompt<'_>) -> Option<Secret>,
) -> Result<(), Failure> {
    let service = CString::new(service)
        .map_err(|_| failure(Kind::Error, "the PAM service name has a NUL"))?;
    let user = CString::new(user).map_err(|_| failure(Kind::Error, "the user name has a NUL"))?;
    let mut f: Answer<'_> = &mut answer;
    let conv = PamConv {
        conv: Some(converse),
        appdata_ptr: (&raw mut f).cast(),
    };
    let mut pamh: *mut PamHandle = std::ptr::null_mut();
    let started = unsafe { pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut pamh) };
    if started != PAM_SUCCESS || pamh.is_null() {
        return Err(failure(
            Kind::Error,
            format!("PAM could not start (error {started})"),
        ));
    }
    let mut code = unsafe { pam_authenticate(pamh, PAM_DISALLOW_NULL_AUTHTOK) };
    if code == PAM_SUCCESS {
        code = match unsafe { pam_acct_mgmt(pamh, PAM_DISALLOW_NULL_AUTHTOK) } {
            PAM_NEW_AUTHTOK_REQD => PAM_SUCCESS,
            other => other,
        };
    }
    let result = if code == PAM_SUCCESS {
        unsafe { pam_setcred(pamh, PAM_REFRESH_CRED) };
        Ok(())
    } else {
        Err(failure(kind_of(code), message_of(pamh, code)))
    };
    unsafe { pam_end(pamh, code) };
    result
}
