use crate::cmd::Command;
use std::path::PathBuf;

use rot_core::config::{LayerTexts, Loaded as ConfigLoaded};
use rot_core::undo::Undo;
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, Button, ButtonRole, ClipData, ColorButton, ColorPicker, Column, ColumnWidth,
    ComboBox, Container, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, DragActions,
    DragIcon, Event, FILE_OK, FileDialog, IconGrid, Id, JobFailed, Label, Layout, List, ListRow,
    LookOverride, MESSAGE_CONFIRM, MenuBar, MenuItem, MenuSpec, Message, MessageDialog, Rgba,
    Separator, Space, SplitPane, StatusBar, TEXT_MIMES, Table, Tabs, Tone, Track, Ui, Waker,
    WidgetId, standard_menu_bar,
};

use crate::config::Config;
use crate::contrast;
use crate::derive;
use crate::formats::{self, Format, Style};
use crate::palette::{self, Kind, Palette, Swatch};
use crate::pick;
use crate::store;
use crate::swatches::Swatches;

const CANCEL: u32 = 0;
const OK: u32 = 1;
const ABOUT: rot_ui::About = rot_ui::about!("Color", "org.rot.Color");
const NAME: &str = "name";
const THEME: &str = "Rot theme";
const URI_LIST: &str = "text/uri-list";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Fmt(Format),
    Cmyk,
    Name,
}

enum Tag {
    NewPalette { add: bool },
    Rename(usize),
    Delete(usize),
    ReplaceFile(PathBuf, Kind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Import,
    Export,
}

struct Edit {
    before: Vec<Palette>,
    after: Vec<Palette>,
}

struct Picked(Result<Option<Rgba>, String>);

pub struct ColorApp {
    cfg: Config,
    component: Component,
    menu: Id<MenuBar>,
    cur: Rgba,
    bg: Rgba,
    picker: Id<ColorPicker>,
    values: Vec<(Shown, Id<Label>, WidgetId)>,
    list: Id<List>,
    selected: usize,
    user: Vec<Palette>,
    undo: Undo<Edit>,
    theme: Palette,
    grid: Id<IconGrid<Swatches>>,
    derived: Id<Table<Swatches>>,
    history_grid: Id<IconGrid<Swatches>>,
    history: Vec<Rgba>,
    bg_button: Id<ColorButton>,
    lines: Vec<Id<Label>>,
    sample: Id<Label>,
    status: Id<StatusBar>,
    format_box: Id<ComboBox>,
    waker: Option<Waker>,
    picking: bool,
    file_dialog: Option<(DialogId, FileKind)>,
    preferences: Option<Option<String>>,
}

impl ColorApp {
    pub fn build(
        ui: &mut Ui,
        loaded: ConfigLoaded<Config>,
        component: Component,
        initial: Option<Rgba>,
        preferences: Option<Option<String>>,
    ) -> ColorApp {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let m = ui.theme().metrics;
        let (tokens_colors, edge) = {
            let t = ui.theme();
            (t.tokens.colors.clone(), t.tokens.colors.separator)
        };
        let cur = initial.unwrap_or(tokens_colors.accent);
        let bg = tokens_colors.background;
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(root, menu_bar(), Layout::default());
        ui.add(root, Separator::horizontal(), Layout::default());
        let split = ui.add(root, SplitPane::side(&m), Layout::default().grow(1.0));
        let list = ui.add(
            split,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default().grow(1.0),
        );
        let main = ui.add(
            split,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm)
                .grow(1.0),
        );
        let top = ui.add(
            main,
            Container::new(),
            Layout::row().gap(Space::Md).align(Align::Start),
        );
        let input = ui.add(
            top,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .shrink(0.0),
        );
        let picker = ui.add(input, ColorPicker::new(cur).alpha(true), Layout::default());
        let format_row = ui.add(
            input,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        ui.add(format_row, Label::new("Copy as"), Layout::default());
        let format_box = ui.add(
            format_row,
            ComboBox::new(Format::ALL.iter().map(|f| f.label()), None),
            Layout::default(),
        );
        let rows = ui.add(
            top,
            Container::new(),
            Layout::grid_cols(&[Track::Auto, Track::Fr(1.0), Track::Auto])
                .gap(Space::Sm)
                .grow(1.0),
        );
        let mut values = Vec::new();
        let kinds = Format::ALL
            .iter()
            .map(|f| (Shown::Fmt(*f), f.label()))
            .chain([(Shown::Cmyk, "CMYK (naive)"), (Shown::Name, "Nearest name")]);
        for (kind, label) in kinds {
            ui.add(rows, Label::new(label).tone(Tone::Muted), Layout::default());
            let value = ui.add(rows, Label::new(""), Layout::default().grow(1.0));
            let copy = ui.add(rows, Button::new("Copy"), Layout::default());
            values.push((kind, value, copy.id()));
        }
        let tabs = ui.add(
            main,
            Tabs::new(["Palette", "Derived", "Contrast"]),
            Layout::default().grow(1.0),
        );
        let grid = ui.add(
            tabs,
            IconGrid::new(Swatches::new(edge))
                .multi(false)
                .icon_size(m.icon_md),
            Layout::default().grow(1.0),
        );
        let derived = ui.add(
            tabs,
            Table::new(
                vec![
                    Column::new("Color").width(ColumnWidth::Fr(1.0)),
                    Column::new("Hex").chars(10.0),
                ],
                Swatches::new(edge),
            )
            .single_click(true),
            Layout::default().grow(1.0),
        );
        let contrast_page = ui.add(
            tabs,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm),
        );
        let bg_row = ui.add(
            contrast_page,
            Container::new(),
            Layout::row().gap(Space::Sm),
        );
        ui.add(bg_row, Label::new("Background"), Layout::default());
        let bg_button = ui.add(bg_row, ColorButton::new(bg), Layout::default());
        let lines = (0..contrast::LINES)
            .map(|_| ui.add(contrast_page, Label::new(""), Layout::default()))
            .collect();
        let sample = ui.add(
            contrast_page,
            Label::new("The quick brown fox jumps over the lazy dog"),
            Layout::default().pad(Space::Md),
        );
        let history_grid = ui.add(
            main,
            IconGrid::new(Swatches::new(edge))
                .multi(false)
                .icon_size(m.icon_sm),
            Layout::default().height(m.icon_xl),
        );
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let (user, problems) = store::load_all();
        let history = store::load_history(cfg.color.history);
        let mut app = ColorApp {
            cfg,
            component,
            cur,
            bg,
            picker,
            values,
            list,
            selected: 0,
            user,
            undo: Undo::default(),
            theme: Palette {
                name: THEME.into(),
                swatches: tokens_colors
                    .named()
                    .into_iter()
                    .map(|(name, color)| Swatch {
                        color,
                        name: name.to_owned(),
                    })
                    .collect(),
            },
            menu,
            grid,
            derived,
            history_grid,
            history,
            bg_button,
            lines,
            sample,
            status,
            format_box,
            waker: None,
            picking: false,
            file_dialog: None,
            preferences,
        };
        app.bind_keys(ui);
        app.fill_list(ui);
        app.refresh(ui);
        app.fill_history(ui);
        if let Some(p) = problem {
            app.problem(ui, p);
        } else if let Some(p) = problems.into_iter().next() {
            app.problem(ui, p);
        }
        let accepted: Vec<&str> = TEXT_MIMES.into_iter().chain([URI_LIST]).collect();
        ui.accept_drops(root, &accepted);
        ui.set_focus(Some(picker.id()));
        app
    }

    fn style(&self) -> Style {
        Style {
            uppercase: self.cfg.color.uppercase_hex,
            alpha: self.cfg.color.alpha,
        }
    }

    fn text_of(&self, shown: Shown) -> String {
        match shown {
            Shown::Fmt(f) => formats::render(self.cur, f, self.style()),
            Shown::Cmyk => formats::cmyk(self.cur),
            Shown::Name => formats::nearest_name(self.cur),
        }
    }

    fn set_color(&mut self, ui: &mut Ui, c: Rgba, remember: bool, sync_picker: bool) {
        self.cur = c;
        if sync_picker {
            ui.update(self.picker, |p| p.set_value(c));
        }
        if remember {
            self.remember(ui, c);
        }
        self.refresh(ui);
    }

    fn refresh(&mut self, ui: &mut Ui) {
        let texts: Vec<(Id<Label>, String)> = self
            .values
            .iter()
            .map(|(k, id, _)| (*id, self.text_of(*k)))
            .collect();
        for (id, t) in texts {
            ui.update(id, |l| l.set_text(t));
        }
        self.sync_format(ui);
        let mut rows = derive::derived(self.cur);
        rows.insert(0, Swatch::new(self.cur));
        if let Some(first) = rows.first_mut() {
            first.name = "Current".into();
        }
        ui.update(self.derived, |t| {
            t.update(|m| m.set(rows));
            true
        });
        self.refresh_contrast(ui);
    }

    fn sync_format(&mut self, ui: &mut Ui) {
        let f = Format::parse(&self.cfg.color.format).unwrap_or_default();
        let at = Format::ALL.iter().position(|x| *x == f);
        ui.update(self.format_box, |c| c.set_value(at));
        let text = format!(
            "{}: {}",
            f.label(),
            formats::render(self.cur, f, self.style())
        );
        ui.update(self.status, |s| s.set_field("format", text));
    }

    fn format_chosen(&mut self, ui: &mut Ui, at: usize) {
        let Some(f) = Format::ALL.get(at) else { return };
        if let Err(e) = self
            .component
            .set_value("color.format", toml::Value::String(f.name().to_owned()))
        {
            self.problem(ui, format!("{e:#}"));
        }
        self.cfg.color.format = f.name().to_owned();
        self.sync_format(ui);
    }

    fn drag_started(&mut self, ui: &mut Ui, w: WidgetId, key: u64) {
        let color = if w == self.grid.id() {
            ui.get(self.grid).and_then(|g| g.model().color(key))
        } else if w == self.derived.id() {
            ui.get(self.derived).and_then(|t| t.model().color(key))
        } else if w == self.history_grid.id() {
            ui.get(self.history_grid).and_then(|g| g.model().color(key))
        } else {
            None
        };
        let Some(c) = color else { return };
        let f = Format::parse(&self.cfg.color.format).unwrap_or_default();
        let text = formats::render(c, f, self.style());
        ui.start_drag(
            w,
            ClipData::text(text.clone()),
            DragActions::COPY,
            DragIcon {
                label: text,
                image: None,
            },
        );
    }

    fn dropped(&mut self, ui: &mut Ui, data: &ClipData) {
        if let Some(bytes) = data.produce(URI_LIST) {
            let paths = rot_ui::uri_list_paths(&bytes);
            for path in paths.iter().filter(|p| p.is_file()) {
                self.import(ui, path);
            }
            return;
        }
        if let Some(text) = data.read_text() {
            self.pasted(ui, text.as_bytes());
        }
    }

    fn refresh_contrast(&mut self, ui: &mut Ui) {
        let report = contrast::report(self.cur, self.bg);
        for (id, (text, tone)) in self.lines.clone().into_iter().zip(report) {
            ui.update(id, |l| {
                let a = l.set_text(text);
                let b = l.set_tone(tone);
                a | b
            });
        }
        let fg = contrast::over(self.cur, self.bg);
        ui.set_look(
            self.sample.id(),
            LookOverride {
                bg: Some(Some(self.bg.with_alpha(255))),
                fg: Some(fg),
                ..LookOverride::default()
            },
        );
    }

    fn remember(&mut self, ui: &mut Ui, c: Rgba) {
        self.history.retain(|h| *h != c);
        self.history.insert(0, c);
        self.history.truncate(self.cfg.color.history);
        self.fill_history(ui);
        if let Err(e) = store::save_history(&self.history) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn fill_history(&mut self, ui: &mut Ui) {
        let items: Vec<Swatch> = self.history.iter().map(|c| Swatch::new(*c)).collect();
        ui.update(self.history_grid, |g| {
            g.update(|m| m.set(items));
            true
        });
    }

    fn palette(&self) -> &Palette {
        match self.selected.checked_sub(1).and_then(|i| self.user.get(i)) {
            Some(p) => p,
            None => &self.theme,
        }
    }

    fn user_index(&self) -> Option<usize> {
        self.selected
            .checked_sub(1)
            .filter(|i| *i < self.user.len())
    }

    fn fill_list(&mut self, ui: &mut Ui) {
        let mut rows = vec![ListRow::new(THEME).detail(self.theme.swatches.len().to_string())];
        rows.extend(
            self.user
                .iter()
                .map(|p| ListRow::new(p.name.clone()).detail(p.swatches.len().to_string())),
        );
        let sel = self.selected;
        ui.update(self.list, |l| {
            let a = l.set_rows(rows);
            let b = l.set_value(Some(sel));
            a | b
        });
        self.fill_grid(ui);
    }

    fn fill_grid(&mut self, ui: &mut Ui) {
        let items = self.palette().swatches.clone();
        ui.update(self.grid, |g| {
            g.update(|m| m.set(items));
            true
        });
    }

    fn select_palette(&mut self, ui: &mut Ui, row: usize) {
        self.selected = row.min(self.user.len());
        self.fill_grid(ui);
    }

    fn save_palette(&mut self, ui: &mut Ui, index: usize) {
        if let Some(p) = self.user.get(index)
            && let Err(e) = store::save(p)
        {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn tracked(&mut self, ui: &mut Ui, f: impl FnOnce(&mut Self, &mut Ui)) {
        let before = self.user.clone();
        f(self, ui);
        if self.user != before {
            self.undo.record(Edit {
                before,
                after: self.user.clone(),
            });
        }
        self.sync_undo(ui);
    }

    fn sync_undo(&mut self, ui: &mut Ui) {
        let (u, r) = (self.undo.can_undo(), self.undo.can_redo());
        ui.update(self.menu, |m| {
            let a = m.set_enabled(Command::Undo.name(), u);
            let b = m.set_enabled(Command::Redo.name(), r);
            a | b
        });
    }

    fn step(&mut self, ui: &mut Ui, redo: bool) {
        let next = if redo {
            self.undo.redo().map(|e| e.after.clone())
        } else {
            self.undo.undo().map(|e| e.before.clone())
        };
        match next {
            Some(state) => self.restore(ui, state),
            None => self.say(ui, "There is nothing to undo or redo."),
        }
    }

    fn restore(&mut self, ui: &mut Ui, state: Vec<Palette>) {
        let previous = std::mem::take(&mut self.user);
        for old in &previous {
            if !state
                .iter()
                .any(|p| store::stem(&p.name) == store::stem(&old.name))
                && let Err(e) = store::delete(&old.name)
            {
                self.problem(ui, format!("{e:#}"));
            }
        }
        for p in &state {
            if let Err(e) = store::save(p) {
                self.problem(ui, format!("{e:#}"));
            }
        }
        self.user = state;
        self.selected = self.selected.min(self.user.len());
        self.fill_list(ui);
    }

    fn after_edit(&mut self, ui: &mut Ui, index: usize) {
        self.save_palette(ui, index);
        self.fill_list(ui);
    }

    fn copy_text(&mut self, ui: &mut Ui, text: String) {
        ui.set_clipboard(ClipData::text(text.clone()));
        self.say(ui, format!("Copied {text}"));
    }

    fn copy_preferred(&mut self, ui: &mut Ui) {
        let f = Format::parse(&self.cfg.color.format).unwrap_or_default();
        let t = formats::render(self.cur, f, self.style());
        self.copy_text(ui, t);
    }

    fn start_pick(&mut self, ui: &mut Ui) {
        if self.picking {
            return;
        }
        if !pick::available() {
            self.problem(ui, "Install rot-capture to pick colors from the screen.");
            return;
        }
        let Some(w) = &self.waker else { return };
        match w.spawn_job("color-pick", || {
            Picked(pick::pick().map_err(|e| format!("{e:#}")))
        }) {
            Ok(()) => {
                self.picking = true;
                self.say(ui, "Click a pixel on the screen. Escape cancels.");
            }
            Err(e) => self.problem(ui, format!("cannot start the picker: {e}")),
        }
    }

    fn picked(&mut self, ui: &mut Ui, p: Picked) {
        self.picking = false;
        match p.0 {
            Ok(Some(c)) => {
                self.set_color(ui, c, true, true);
                self.say(ui, format!("Picked {}", c.hex()));
            }
            Ok(None) => {
                self.clear_status(ui);
            }
            Err(e) => self.problem(ui, e),
        }
    }

    fn pasted(&mut self, ui: &mut Ui, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        match Rgba::parse_css(&text) {
            Ok(c) => self.set_color(ui, c, true, true),
            Err(_) => self.problem(ui, format!("{:?} is not a color.", text.trim())),
        }
    }

    fn add_to_palette(&mut self, ui: &mut Ui) {
        match self.user_index() {
            Some(i) => {
                let c = self.cur;
                if let Some(p) = self.user.get_mut(i) {
                    p.swatches.push(Swatch::new(c));
                }
                self.after_edit(ui, i);
                self.say(ui, "Added to the palette.");
            }
            None if self.user.is_empty() => self.name_dialog(
                ui,
                "New palette",
                "Create",
                "",
                Tag::NewPalette { add: true },
            ),
            None => self.problem(ui, "Choose one of your palettes first."),
        }
    }

    fn name_dialog(&mut self, ui: &mut Ui, title: &str, button: &str, value: &str, tag: Tag) {
        let spec = DialogSpec::new(title, DialogBody::Text("Name of the palette.".into()))
            .text_field(NAME, "Name", value)
            .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(OK, button, ButtonRole::Primary));
        ui.open_dialog_tagged(spec, tag);
    }

    fn rename_palette(&mut self, ui: &mut Ui) {
        match self.user_index() {
            Some(i) => {
                let name = self.user.get(i).map(|p| p.name.clone()).unwrap_or_default();
                self.name_dialog(ui, "Rename palette", "Rename", &name, Tag::Rename(i));
            }
            None => self.problem(ui, "The Rot theme palette cannot be renamed."),
        }
    }

    fn delete_palette(&mut self, ui: &mut Ui) {
        let Some(i) = self.user_index() else {
            self.problem(ui, "The Rot theme palette cannot be deleted.");
            return;
        };
        let name = self.user.get(i).map(|p| p.name.clone()).unwrap_or_default();
        let m = MessageDialog::confirm(
            "Delete palette",
            format!("Delete the palette {name}?"),
            "Delete",
        )
        .destructive();
        ui.open_dialog_tagged(m.spec(), Tag::Delete(i));
    }

    fn created(&mut self, ui: &mut Ui, name: &str, add: bool) {
        let name = name.trim();
        if name.is_empty() {
            self.problem(ui, "A palette needs a name.");
            return;
        }
        if self
            .user
            .iter()
            .any(|p| store::stem(&p.name) == store::stem(name))
        {
            self.problem(ui, format!("A palette named {name} already exists."));
            return;
        }
        let mut p = Palette {
            name: name.to_owned(),
            swatches: Vec::new(),
        };
        if add {
            p.swatches.push(Swatch::new(self.cur));
        }
        self.user.push(p);
        self.selected = self.user.len();
        let i = self.user.len() - 1;
        self.after_edit(ui, i);
    }

    fn renamed(&mut self, ui: &mut Ui, i: usize, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.problem(ui, "A palette needs a name.");
            return;
        }
        let Some(old) = self.user.get(i).map(|p| p.name.clone()) else {
            return;
        };
        if store::stem(&old) != store::stem(name)
            && self
                .user
                .iter()
                .any(|p| store::stem(&p.name) == store::stem(name))
        {
            self.problem(ui, format!("A palette named {name} already exists."));
            return;
        }
        if let Some(p) = self.user.get_mut(i) {
            p.name = name.to_owned();
        }
        if store::stem(&old) != store::stem(name)
            && let Err(e) = store::delete(&old)
        {
            self.problem(ui, format!("{e:#}"));
        }
        self.after_edit(ui, i);
    }

    fn deleted(&mut self, ui: &mut Ui, i: usize) {
        let Some(p) = self.user.get(i).cloned() else {
            return;
        };
        match store::delete(&p.name) {
            Ok(()) => {
                self.user.remove(i);
                self.selected = 0;
                self.fill_list(ui);
            }
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn chosen_swatch(&self, ui: &Ui) -> Option<usize> {
        let key = ui.get(self.grid)?.cursor_key()?;
        usize::try_from(key).ok()
    }

    fn remove_swatch(&mut self, ui: &mut Ui) {
        let (Some(i), Some(s)) = (self.user_index(), self.chosen_swatch(ui)) else {
            return;
        };
        if let Some(p) = self.user.get_mut(i)
            && s < p.swatches.len()
        {
            p.swatches.remove(s);
            self.after_edit(ui, i);
        }
    }

    fn move_swatch(&mut self, ui: &mut Ui, later: bool) {
        let (Some(i), Some(s)) = (self.user_index(), self.chosen_swatch(ui)) else {
            return;
        };
        let Some(p) = self.user.get_mut(i) else {
            return;
        };
        let to = if later { s + 1 } else { s.wrapping_sub(1) };
        if s >= p.swatches.len() || to >= p.swatches.len() {
            return;
        }
        p.swatches.swap(s, to);
        self.after_edit(ui, i);
        ui.update(self.grid, |g| g.select_keys(&[to as u64]));
    }

    fn file_dialog(&mut self, ui: &mut Ui, kind: FileKind) {
        let dlg = match kind {
            FileKind::Import => FileDialog::open()
                .title("Import palette")
                .filter("Palettes", &["*.gpl", "*.txt", "*.css", "*.json"])
                .filter("All files", &[]),
            FileKind::Export => FileDialog::save(format!("{}.gpl", self.palette().name))
                .title("Export palette")
                .filter("GIMP palette", &["*.gpl"])
                .filter("CSS custom properties", &["*.css"])
                .filter("JSON array", &["*.json"])
                .filter("Plain list", &["*.txt"]),
        };
        let id = ui.open_file_dialog(dlg);
        self.file_dialog = Some((id, kind));
    }

    fn file_chosen(&mut self, ui: &mut Ui, kind: FileKind, result: &DialogResult) {
        if !result.is(FILE_OK) {
            return;
        }
        let Some(mut path) = result.paths().into_iter().next() else {
            return;
        };
        match kind {
            FileKind::Import => self.import(ui, &path),
            FileKind::Export => {
                if path.extension().is_none() {
                    path.set_extension("gpl");
                }
                let k = Kind::of(&path);
                if path.exists() {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let m = MessageDialog::confirm(
                        "Replace file",
                        format!("Replace {name}?"),
                        "Replace",
                    )
                    .destructive();
                    ui.open_dialog_tagged(m.spec(), Tag::ReplaceFile(path, k));
                } else {
                    self.export(ui, &path, k);
                }
            }
        }
    }

    fn import(&mut self, ui: &mut Ui, path: &std::path::Path) {
        let text = match rot_sys::fsutil::read_capped(path, 4 << 20) {
            Ok(t) => t,
            Err(e) => return self.problem(ui, format!("{}: {e:#}", path.display())),
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported")
            .to_owned();
        let mut p = match palette::parse(Kind::of(path), &stem, &text) {
            Ok(p) => p,
            Err(e) => return self.problem(ui, format!("{}: {e}", path.display())),
        };
        if p.name.is_empty() {
            p.name = stem;
        }
        while self
            .user
            .iter()
            .any(|u| store::stem(&u.name) == store::stem(&p.name))
        {
            p.name.push_str(" copy");
        }
        let n = p.swatches.len();
        self.user.push(p);
        self.selected = self.user.len();
        let i = self.user.len() - 1;
        self.after_edit(ui, i);
        self.say(ui, format!("Imported {n} colors."));
    }

    fn export(&mut self, ui: &mut Ui, path: &std::path::Path, kind: Kind) {
        let text = palette::write(kind, self.palette());
        match rot_sys::fsutil::atomic_write(path, text.as_bytes(), 0o644) {
            Ok(()) => self.say(ui, format!("Exported to {}.", path.display())),
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, result: DialogResult) {
        if let Some((fid, kind)) = self.file_dialog
            && fid == id
        {
            self.file_dialog = None;
            self.file_chosen(ui, kind, &result);
            return;
        }
        let Some(tag) = ui.take_dialog_tag::<Tag>(id) else {
            return;
        };
        match tag {
            Tag::NewPalette { add } if result.is(OK) => {
                let name = result.text(NAME).unwrap_or_default().to_owned();
                self.created(ui, &name, add);
            }
            Tag::Rename(i) if result.is(OK) => {
                let name = result.text(NAME).unwrap_or_default().to_owned();
                self.renamed(ui, i, &name);
            }
            Tag::Delete(i) if result.is(MESSAGE_CONFIRM) => self.deleted(ui, i),
            Tag::ReplaceFile(path, kind) if result.is(MESSAGE_CONFIRM) => {
                self.export(ui, &path, kind);
            }
            _ => {}
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::Quit | Command::Close => ui.quit(),
            Command::Pick => self.start_pick(ui),
            Command::Undo => self.step(ui, false),
            Command::Redo => self.step(ui, true),
            Command::CopyColor | Command::Copy => self.copy_preferred(ui),
            Command::PasteColor | Command::Paste => ui.paste_as(self.picker.id(), &TEXT_MIMES),
            Command::AddToPalette => self.add_to_palette(ui),
            Command::NewPalette => self.name_dialog(
                ui,
                "New palette",
                "Create",
                "",
                Tag::NewPalette { add: false },
            ),
            Command::RenamePalette => self.rename_palette(ui),
            Command::DeletePalette => self.delete_palette(ui),
            Command::RemoveSwatch => self.remove_swatch(ui),
            Command::SwatchEarlier => self.move_swatch(ui, false),
            Command::SwatchLater => self.move_swatch(ui, true),
            Command::Import => self.file_dialog(ui, FileKind::Import),
            Command::Export => self.file_dialog(ui, FileKind::Export),
        }
    }

    fn row_selected(&mut self, ui: &mut Ui, w: WidgetId, key: u64) {
        let color = if w == self.grid.id() {
            ui.get(self.grid).and_then(|g| g.model().color(key))
        } else if w == self.derived.id() {
            ui.get(self.derived).and_then(|t| t.model().color(key))
        } else if w == self.history_grid.id() {
            ui.get(self.history_grid).and_then(|g| g.model().color(key))
        } else {
            None
        };
        if let Some(c) = color {
            self.set_color(ui, c, w != self.history_grid.id(), true);
        }
    }
}

fn menu_bar() -> MenuBar {
    let item = |label: &str, command: Command| MenuItem::new(label, command);
    standard_menu_bar(MenuSpec {
        file: vec![
            item("Pick from screen", Command::Pick),
            MenuItem::separator(),
            item("Import palette\u{2026}", Command::Import),
            item("Export palette\u{2026}", Command::Export),
        ],
        edit: vec![
            item("Undo", Command::Undo),
            item("Redo", Command::Redo),
            MenuItem::separator(),
            item("Copy color", Command::CopyColor),
            item("Paste color", Command::PasteColor),
        ],
        menus: vec![(
            "Palette".to_string(),
            vec![
                item("Add color", Command::AddToPalette),
                item("Remove color", Command::RemoveSwatch),
                item("Move earlier", Command::SwatchEarlier),
                item("Move later", Command::SwatchLater),
                MenuItem::separator(),
                item("New palette\u{2026}", Command::NewPalette),
                item("Rename palette\u{2026}", Command::RenamePalette),
                item("Delete palette", Command::DeletePalette),
            ],
        )],
        ..MenuSpec::default()
    })
}

impl App for ColorApp {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.sync_undo(ui);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Picked>() {
            Ok(p) => return self.picked(ui, *p),
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.picking = false;
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.run(ui, Command::Quit),
            Event::Command(c) => self.tracked(ui, |s, ui| s.command(ui, &c)),
            Event::Changed(w) if w == self.picker.id() => {
                if let Some(c) = ui.get(self.picker).map(ColorPicker::value) {
                    self.set_color(ui, c, false, false);
                }
            }
            Event::Submitted(w) if w == self.picker.id() => {
                let c = self.cur;
                self.remember(ui, c);
            }
            Event::Changed(w) if w == self.bg_button.id() => {
                if let Some(c) = ui.get(self.bg_button).map(ColorButton::value) {
                    self.bg = c;
                    self.refresh_contrast(ui);
                }
            }
            Event::Activated(w, row) if w == self.list.id() => self.select_palette(ui, row),
            Event::RowSelected(w, Some(key)) => self.row_selected(ui, w, key),
            Event::Pasted(w, _, data) if w == self.picker.id() => self.pasted(ui, &data),
            Event::SelectionChanged(w, at) if w == self.format_box.id() => {
                self.format_chosen(ui, at)
            }
            Event::DragStarted(w, Some(key)) => self.drag_started(ui, w, key),
            Event::Dropped(_, data, _) => self.dropped(ui, &data),
            Event::Clicked(w) => {
                let hit = self
                    .values
                    .iter()
                    .find(|(_, _, b)| *b == w)
                    .map(|(k, _, _)| *k);
                if let Some(k) = hit {
                    let t = self.text_of(k);
                    self.copy_text(ui, t);
                }
            }
            Event::DialogClosed(id, r) => self.tracked(ui, |s, ui| s.dialog_closed(ui, id, r)),
            _ => {}
        }
    }
}

impl StatusReport for ColorApp {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for ColorApp {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: ABOUT,
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        self.cfg = loaded.value;
        self.history.truncate(self.cfg.color.history);
        self.bind_keys(ui);
        self.fill_history(ui);
        self.refresh(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}
