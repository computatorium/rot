pub fn clock_ticks() -> u64 {
    rustix::param::clock_ticks_per_second()
}

pub fn page_size() -> u64 {
    u64::try_from(rustix::param::page_size()).unwrap_or(4096)
}

pub fn physical_memory() -> u64 {
    let info = rustix::system::sysinfo();
    Some(info.totalram)
        .filter(|n| *n > 0)
        .map_or(u64::MAX, |n| {
            n.saturating_mul(u64::from(info.mem_unit.max(1)))
        })
}

pub fn boot_time() -> std::time::Duration {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    std::time::Duration::new(
        u64::try_from(ts.tv_sec).unwrap_or(0),
        u32::try_from(ts.tv_nsec).unwrap_or(0),
    )
}
