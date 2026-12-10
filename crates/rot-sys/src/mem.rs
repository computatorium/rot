#![allow(unsafe_code, reason = "libc call behind this module's safe API")]

pub fn release_heap() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}
