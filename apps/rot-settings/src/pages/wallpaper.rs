use rot_ui::Image;

use crate::live::Feed;
use crate::model::{Group, Item, Kind, Page};
use crate::schemas;

pub const ID: &str = "wallpaper";

pub const IMAGE_KEY: &str = "background.image";

#[derive(Default)]
pub struct Preview {
    pub path: String,
    pub image: Feed<Image>,
}

fn preview(p: &Preview) -> Item {
    let kind = if p.path.is_empty() {
        Kind::Value("No picture is set; the colour below fills the screen.".into())
    } else {
        match &p.image {
            Feed::Loading => Kind::Value("Loading the picture\u{2026}".into()),
            Feed::Down(e) => Kind::Value(e.clone()),
            Feed::Up(img) => Kind::Preview(img.clone()),
        }
    };
    Item::new("wallpaper.preview", "Current wallpaper", kind)
}

pub fn page(p: &Preview) -> Page {
    let settings = schemas::find("wm")
        .map(|wm| schemas::items(wm, &[IMAGE_KEY, "background.fit", "background.color"]))
        .unwrap_or_default();
    Page {
        id: ID,
        title: "Wallpaper",
        keywords: &[
            "background",
            "desktop picture",
            "image",
            "backdrop",
            "colour",
        ],
        groups: vec![
            Group::new("Preview", vec![preview(p)]),
            Group::new("Wallpaper", settings),
        ],
    }
}
