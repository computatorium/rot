pub use rot_desktop::store::{Env, Layers, Loaded, Saved, Target, load_all, reset, write};

pub fn env() -> anyhow::Result<Env> {
    Env::system(crate::schemas::all(), |layers| {
        rot_wm::validate_layers(layers).map(|_| ())
    })
}
