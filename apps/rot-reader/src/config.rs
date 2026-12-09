use anyhow::{Result, bail};
use rot_ui::{Fit, KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "reader",
        schema: 1,
        migrations: &[|_| {}],
    };

pub const FILE: &str = "reader.toml";

pub const LAYOUTS: [&str; 2] = ["continuous", "single"];
pub const ZOOM_FIT_WIDTH: &str = "fit-width";
pub const ZOOM_FIT_PAGE: &str = "fit-page";
pub const EM_RANGE: (f32, f32) = (6.0, 36.0);

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub reader: Reader,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Reader {
    pub layout: String,
    pub dual: bool,
    pub dual_first_single: bool,
    pub zoom: String,
    pub sidebar: bool,
    pub night: bool,
    pub reflow_em: f32,
    pub cache_mb: u32,
    pub restore_position: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Reader {
            layout: "continuous".into(),
            dual: false,
            dual_first_single: true,
            zoom: ZOOM_FIT_WIDTH.into(),
            sidebar: true,
            night: false,
            reflow_em: 11.0,
            cache_mb: 256,
            restore_position: true,
        }
    }
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::global("open", "Ctrl+O"),
    KeyDef::focused("next_page", "PageDown|Space"),
    KeyDef::focused("previous_page", "PageUp|Shift+Space"),
    KeyDef::focused("first_page", "Home"),
    KeyDef::focused("last_page", "End"),
    KeyDef::global("goto_page", "Ctrl+L"),
    KeyDef::global("zoom_in", "Ctrl+=|Ctrl++"),
    KeyDef::global("zoom_out", "Ctrl+-"),
    KeyDef::global("zoom_actual", "Ctrl+0"),
    KeyDef::focused("fit_width", "w"),
    KeyDef::focused("fit_page", "z"),
    KeyDef::global("back", "Alt+Left"),
    KeyDef::global("forward", "Alt+Right"),
    KeyDef::global("rotate_left", "Ctrl+Left"),
    KeyDef::global("rotate_right", "Ctrl+Right"),
    KeyDef::global("sidebar", "F9"),
    KeyDef::global("presentation", "F5"),
    KeyDef::global("fullscreen", "F11"),
    KeyDef::global("night", "Ctrl+I"),
    KeyDef::global("bookmark", "Ctrl+D"),
    KeyDef::global("properties", "Alt+Return"),
    KeyDef::global("print", "Ctrl+P"),
    KeyDef::global("save", "Ctrl+S"),
    KeyDef::global("reload", "Ctrl+R"),
    KeyDef::global("find_next", "F3|Ctrl+G"),
    KeyDef::global("find_previous", "Shift+F3|Ctrl+Shift+G"),
    KeyDef::focused("dual", "d"),
    KeyDef::focused("continuous", "c"),
    KeyDef::global("text_larger", "Ctrl+Shift+="),
    KeyDef::global("text_smaller", "Ctrl+Shift+-"),
    KeyDef::global("refresh", ""),
];

impl Config {
    pub fn validate(&self) -> Result<()> {
        let r = &self.reader;
        if !LAYOUTS.contains(&r.layout.as_str()) {
            bail!(
                "reader.layout: {:?} is not one of {}",
                r.layout,
                LAYOUTS.join(", ")
            );
        }
        if self.fit().is_none() {
            bail!(
                "reader.zoom: {:?} is not {ZOOM_FIT_WIDTH}, {ZOOM_FIT_PAGE} or a percentage",
                r.zoom
            );
        }
        if !(EM_RANGE.0..=EM_RANGE.1).contains(&r.reflow_em) {
            bail!(
                "reader.reflow_em: {} is not in {}..={}",
                r.reflow_em,
                EM_RANGE.0,
                EM_RANGE.1
            );
        }
        if r.cache_mb == 0 {
            bail!("reader.cache_mb: must be at least 1");
        }
        Ok(())
    }

    pub fn fit(&self) -> Option<Fit> {
        match self.reader.zoom.as_str() {
            ZOOM_FIT_WIDTH => Some(Fit::Width),
            ZOOM_FIT_PAGE => Some(Fit::Fill),
            other => other
                .trim_end_matches('%')
                .parse::<f32>()
                .ok()
                .filter(|p| p.is_finite() && *p > 0.0)
                .map(|p| Fit::Zoom(p / 100.0)),
        }
    }

    pub fn paged(&self) -> bool {
        self.reader.layout == "single"
    }

    pub fn cache_bytes(&self) -> usize {
        (self.reader.cache_mb as usize) << 20
    }
}

pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_legacy_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}
