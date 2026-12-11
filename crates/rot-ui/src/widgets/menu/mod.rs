use crate::widget::{Avail, Constraint, MeasureCx, Measured};
use std::time::{Duration, Instant};

use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::shortcut::Shortcuts;
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Key, KeyPress, PaintCx, Role, Widget,
};

use super::{text_origin, within};

mod bar;
mod context;
mod item;
mod mnemonic;
mod nav;
mod panel;

pub use bar::*;
pub use context::*;
pub use item::*;
pub use mnemonic::*;
pub use nav::*;
pub use panel::*;

const REOPEN_GUARD: Duration = Duration::from_millis(250);
