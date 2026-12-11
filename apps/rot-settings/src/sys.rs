use rot_core::service::{self, Manager, UnitState};

pub const TIMER: &str = rot_core::helper::UPDATE_TIMER;
pub const FIREWALL: &str = rot_core::firewall::UNIT;

pub fn timer_state() -> Result<UnitState, String> {
    service::unit_state(Manager::System, TIMER)
}

pub fn firewall_state() -> Result<UnitState, String> {
    service::unit_state(Manager::System, FIREWALL)
}

pub fn restart_unit(unit: &str) -> Result<(), String> {
    service::restart(Manager::User, unit)
}

pub fn set_timer(enable: bool) -> Result<(), String> {
    let verb = if enable { "enable" } else { "disable" };
    rot_core::helper::run(&["update-timer", verb], None).map(|_| ())
}

const USER_UNIT_DIRS: [&str; 2] = ["/etc/systemd/user", "/usr/lib/systemd/user"];

pub fn user_unit(schema: &rot_core::schema::Schema) -> Option<String> {
    let unit = match schema.app() {
        Some(app) => format!("{app}.service"),
        None => format!("rot-{}.service", schema.component()),
    };
    USER_UNIT_DIRS
        .iter()
        .any(|d| std::path::Path::new(d).join(&unit).is_file())
        .then_some(unit)
}

pub fn log_out() -> Result<(), String> {
    rot_desktop::wm::action("exit")
        .map(|_| ())
        .map_err(|e| format!("log out: {e}"))
}
