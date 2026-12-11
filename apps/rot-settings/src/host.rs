use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Host {
    pub updates_json: PathBuf,
    pub wm_sock: Option<PathBuf>,
    pub greetd_config: PathBuf,
    pub session_dirs: Vec<PathBuf>,
}

impl Host {
    pub fn system() -> Host {
        Host {
            updates_json: PathBuf::from("/var/lib/rot/updates.json"),
            wm_sock: rot_desktop::wm::socket(),
            greetd_config: PathBuf::from(rot_core::greeter::CONFIG),
            session_dirs: rot_core::greeter::session_dirs(),
        }
    }
}
