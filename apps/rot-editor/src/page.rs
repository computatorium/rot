use std::ops::Range;
use std::path::{Path, PathBuf};

use rot_ui::{
    Align, Button, Container, FindBar, Id, Label, Layout, Space, TextArea, TextAreaOptions, Tone,
    Ui, WidgetId,
};

use crate::editorconfig::Rules;
use crate::encoding::Charset;
use crate::file::{Eol, Stamp};
use crate::syntax::Syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    Clean,
    Changed,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    None,
    Right,
    Down,
}

pub struct Page {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub untitled: u32,
    pub charset: Charset,
    pub eol: Eol,
    pub syntax: Option<Syntax>,
    pub stamp: Option<Stamp>,
    pub disk: Disk,
    pub read_only: bool,
    pub meta_dirty: bool,
    pub rules: Rules,
    pub indent: Option<(bool, u8)>,
    pub root: Id<Container>,
    pub banner: Id<Container>,
    pub banner_text: Id<Label>,
    pub reload: Id<Button>,
    pub keep: Id<Button>,
    pub editors: Id<Container>,
    pub views: [Id<TextArea>; 2],
    pub split: Split,
    pub find: Id<FindBar>,
    pub find_shown: bool,
    pub scope: Option<Range<usize>>,
    pub matches: Vec<Range<usize>>,
    pub modified: bool,
}

pub struct Init {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub untitled: u32,
    pub charset: Charset,
    pub eol: Eol,
    pub syntax: Option<Syntax>,
    pub stamp: Option<Stamp>,
    pub read_only: bool,
    pub rules: Rules,
    pub options: TextAreaOptions,
    pub text: String,
}

pub fn build(ui: &mut Ui, tabs: WidgetId, init: Init) -> Page {
    let root = ui.add(
        tabs,
        Container::new(),
        Layout::column().align(Align::Stretch).grow(1.0),
    );
    let banner = ui.add(
        root,
        Container::with_background(),
        Layout::row()
            .gap(Space::Sm)
            .pad(Space::Sm)
            .align(Align::Center),
    );
    let banner_text = ui.add(
        banner,
        Label::new("").tone(Tone::Warning),
        Layout::default().grow(1.0),
    );
    let reload = ui.add(banner, Button::new("Reload"), Layout::default());
    let keep = ui.add(banner, Button::new("Keep mine"), Layout::default());
    ui.set_hidden(banner, true);
    let editors = ui.add(
        root,
        Container::new(),
        Layout::row().align(Align::Stretch).grow(1.0),
    );
    let name = init
        .path
        .as_deref()
        .and_then(Path::file_name)
        .map_or_else(|| "Untitled".to_string(), |n| n.to_string_lossy().into_owned());
    let mut ta = TextArea::new().label(name);
    ta.set_options(init.options);
    ta.set_text(&init.text);
    let second = ta.share_buffer();
    let v0 = ui.add(editors, ta, Layout::default().grow(1.0));
    let v1 = ui.add(editors, second, Layout::default().grow(1.0));
    ui.set_hidden(v1, true);
    let find = ui.add(root, FindBar::new(), Layout::default());
    ui.set_hidden(find, true);
    Page {
        id: init.id,
        path: init.path,
        untitled: init.untitled,
        charset: init.charset,
        eol: init.eol,
        syntax: init.syntax,
        stamp: init.stamp,
        disk: Disk::Clean,
        read_only: init.read_only,
        meta_dirty: false,
        rules: init.rules,
        indent: None,
        root,
        banner,
        banner_text,
        reload,
        keep,
        editors,
        views: [v0, v1],
        split: Split::None,
        find,
        find_shown: false,
        scope: None,
        matches: Vec::new(),
        modified: false,
    }
}

impl Page {
    pub fn name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
            None if self.untitled <= 1 => "Untitled".to_string(),
            None => format!("Untitled {}", self.untitled),
        }
    }

    pub fn title(&self) -> String {
        if self.modified {
            format!("\u{2022} {}", self.name())
        } else {
            self.name()
        }
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        self.views.iter().any(|v| w == *v)
    }
}
