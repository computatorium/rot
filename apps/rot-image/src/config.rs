use anyhow::{Result, bail};
use rot_ui::{Backdrop, Fit, KeyDef, KeyMap, Wheel};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "image",
        schema: 1,
        migrations: &[|_| {}],
    };

pub const FILE: &str = "image.toml";

pub const FITS: [&str; 5] = ["window", "width", "height", "fill", "actual"];
pub const SORTS: [&str; 3] = ["name", "modified", "size"];
pub const BACKGROUNDS: [&str; 3] = ["theme", "sunken", "checker"];
pub const WHEELS: [&str; 3] = ["navigate", "zoom", "pan"];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub image: Image,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Image {
    pub fit: String,
    pub sort: String,
    pub sort_desc: bool,
    pub background: String,
    pub smooth_zoom: bool,
    pub keep_zoom: bool,
    pub wheel: String,
    pub max_megapixels: u32,
    pub slideshow_secs: u32,
    pub jpeg_quality: u8,
    pub filmstrip: bool,
    pub info: bool,
    #[serde(rename = "loop")]
    pub wrap: bool,
    pub cache_mb: u32,
    pub confirm_trash: bool,
}

impl Default for Image {
    fn default() -> Self {
        Image {
            fit: "window".into(),
            sort: "name".into(),
            sort_desc: false,
            background: "theme".into(),
            smooth_zoom: false,
            keep_zoom: false,
            wheel: "navigate".into(),
            max_megapixels: 200,
            slideshow_secs: 4,
            jpeg_quality: 90,
            filmstrip: true,
            info: false,
            wrap: true,
            cache_mb: 256,
            confirm_trash: false,
        }
    }
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::focused("next", "Right|Space|PageDown"),
    KeyDef::focused("previous", "Left|Backspace|PageUp"),
    KeyDef::focused("first", "Home"),
    KeyDef::focused("last", "End"),
    KeyDef::focused("random", "g"),
    KeyDef::focused("zoom_in", "=|+|Shift++|Ctrl+=|Ctrl++"),
    KeyDef::focused("zoom_out", "-|Ctrl+-"),
    KeyDef::focused("zoom_fit", "f|Ctrl+0"),
    KeyDef::focused("zoom_fill", "Shift+F"),
    KeyDef::focused("zoom_width", "w"),
    KeyDef::focused("zoom_height", "Shift+W"),
    KeyDef::focused("zoom_actual", "1"),
    KeyDef::global("fullscreen", "F11"),
    KeyDef::global("slideshow", "F5"),
    KeyDef::global("filmstrip", "F4"),
    KeyDef::global("info", "F9"),
    KeyDef::focused("browse", "Return"),
    KeyDef::focused("anim_toggle", "."),
    KeyDef::focused("anim_step", ","),
    KeyDef::focused("rotate_left", "Ctrl+Left|["),
    KeyDef::focused("rotate_right", "Ctrl+Right|]"),
    KeyDef::focused("rotate_180", ""),
    KeyDef::focused("flip_h", "h"),
    KeyDef::focused("flip_v", "v"),
    KeyDef::focused("crop", "c"),
    KeyDef::focused("resize", "Shift+R"),
    KeyDef::global("save", "Ctrl+S"),
    KeyDef::global("save_as", "Ctrl+Shift+S"),
    KeyDef::global("open", "Ctrl+O"),
    KeyDef::global("open_folder", "Ctrl+Shift+O"),
    KeyDef::global("refresh", "Ctrl+R"),
    KeyDef::global("reveal", "Ctrl+E"),
    KeyDef::global("copy_path", "Ctrl+Shift+C"),
    KeyDef::global("open_map", ""),
    KeyDef::focused("trash", "Delete"),
    KeyDef::focused("delete", "Shift+Delete"),
];

impl Config {
    pub fn validate(&self) -> Result<()> {
        let i = &self.image;
        for (key, value, choices) in [
            ("fit", &i.fit, &FITS[..]),
            ("sort", &i.sort, &SORTS[..]),
            ("background", &i.background, &BACKGROUNDS[..]),
            ("wheel", &i.wheel, &WHEELS[..]),
        ] {
            if !choices.contains(&value.as_str()) {
                bail!(
                    "image.{key}: {value:?} is not one of {}",
                    choices.join(", ")
                );
            }
        }
        if !(1..=100).contains(&i.jpeg_quality) {
            bail!("image.jpeg_quality: {} is not in 1..=100", i.jpeg_quality);
        }
        if !(1..=3600).contains(&i.slideshow_secs) {
            bail!(
                "image.slideshow_secs: {} is not in 1..=3600",
                i.slideshow_secs
            );
        }
        if i.max_megapixels == 0 {
            bail!("image.max_megapixels: must be at least 1");
        }
        if i.cache_mb == 0 {
            bail!("image.cache_mb: must be at least 1");
        }
        Ok(())
    }

    pub fn fit(&self) -> Fit {
        match self.image.fit.as_str() {
            "width" => Fit::Width,
            "height" => Fit::Height,
            "fill" => Fit::Fill,
            "actual" => Fit::Actual,
            _ => Fit::Window,
        }
    }

    pub fn backdrop(&self) -> Backdrop {
        match self.image.background.as_str() {
            "sunken" => Backdrop::Sunken,
            "checker" => Backdrop::Checker,
            _ => Backdrop::Plain,
        }
    }

    pub fn wheel(&self) -> Wheel {
        match self.image.wheel.as_str() {
            "zoom" => Wheel::Zoom,
            "pan" => Wheel::Pan,
            _ => Wheel::Navigate,
        }
    }

    pub fn max_pixels(&self) -> u64 {
        u64::from(self.image.max_megapixels) * 1_000_000
    }

    pub fn cache_bytes(&self) -> usize {
        (self.image.cache_mb as usize) << 20
    }
}

pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_legacy_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}
