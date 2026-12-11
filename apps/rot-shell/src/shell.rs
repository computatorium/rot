use crate::config::{Config, Module};
use crate::notify::{Queue, QueueConfig};
use rot_desktop::bluez::BtState;

use crate::quick::Detail;
use crate::sys::{Backlight, Battery, Net, Track, Vol};
use crate::tray::Item;
use crate::wmlink::{Capturing, Layouts};

pub struct Model {
    pub cfg: Config,
    pub queue: Queue,
    pub battery: Option<Battery>,
    pub volume: Option<Vol>,
    pub net: Net,
    pub bluetooth: Option<BtState>,
    pub detail: Detail,
    pub clock_text: String,
    pub tray: Vec<Item>,
    pub brightness: Option<Backlight>,
    pub media: Option<Track>,
    pub keyboard: Option<Layouts>,
    pub capturing: Capturing,
}

pub fn queue_config(cfg: &Config) -> QueueConfig {
    let n = &cfg.notifications;
    QueueConfig {
        max_visible: n.max_visible,
        timeout_low_ms: u64::from(n.timeout_low) * 1000,
        timeout_normal_ms: u64::from(n.timeout_normal) * 1000,
        history: n.history,
        muted: n.muted.clone(),
    }
}

impl Model {
    pub fn apply(&mut self, cfg: Config) {
        self.queue.set_config(queue_config(&cfg));
        self.cfg = cfg;
    }

    pub fn new(cfg: Config) -> Model {
        Model {
            queue: Queue::new(queue_config(&cfg)),
            cfg,
            battery: None,
            volume: None,
            net: Net::UNAVAILABLE,
            bluetooth: None,
            detail: Detail::default(),
            clock_text: String::new(),
            tray: Vec::new(),
            brightness: None,
            media: None,
            keyboard: None,
            capturing: Capturing::default(),
        }
    }

    pub fn tray_upsert(&mut self, item: Item) {
        match self.tray.iter_mut().find(|t| t.id == item.id) {
            Some(t) => *t = item,
            None => self.tray.push(item),
        }
    }

    pub fn tray_gone(&mut self, id: &str) -> bool {
        let n = self.tray.len();
        self.tray.retain(|t| t.id != id);
        self.tray.len() != n
    }

    pub fn tray_clear(&mut self) -> bool {
        !std::mem::take(&mut self.tray).is_empty()
    }

    pub fn tray_menu(&mut self, id: &str, menu: Option<rot_ui::Menu>) -> bool {
        match self.tray.iter_mut().find(|t| t.id == id) {
            Some(t) if t.menu != menu => {
                t.menu = menu;
                true
            }
            _ => false,
        }
    }

    pub fn uses(&self, m: Module) -> bool {
        let b = &self.cfg.bar;
        b.left.contains(&m) || b.center.contains(&m) || b.right.contains(&m)
    }
}
