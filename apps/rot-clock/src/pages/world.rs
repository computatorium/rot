use crate::cmd::Command;
use std::cell::RefCell;
use std::rc::Rc;

use jiff::tz::TimeZone;
use rot_ui::{
    Align, ButtonRole, Cell, Column, ColumnWidth, Container, DialogBody, DialogButton, DialogSpec,
    DialogWidth, Empty, Id, Label, Layout, Menu, MenuItem, SearchField, SidebarStack, Space, Table,
    TableModel, TextRole, Tone, Ui,
};

use super::{Ctx, key_of, page, role};
use crate::moment::{self, PlaceView};
use crate::zones::{self, Zone};
use rot_ui::{Field, Finder, Found};

struct PlaceRow {
    key: u64,
    zone: String,
    place: String,
    view: Option<PlaceView>,
}

#[derive(Default)]
pub struct PlaceModel {
    rows: Vec<PlaceRow>,
}

impl TableModel for PlaceModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        let Some(v) = &r.view else {
            return match column {
                0 => Cell::text(&r.place),
                2 => Cell::text("Unknown time zone").tone(Tone::Warning),
                _ => Cell::text(""),
            };
        };
        match column {
            0 => Cell::text(&r.place),
            1 => Cell::number(&v.time),
            2 => Cell::text(&v.offset).tone(Tone::Muted),
            _ if v.night => Cell::text("Night").tone(Tone::Muted),
            _ => Cell::text("Day"),
        }
    }
}

pub struct WorldPage {
    time: Id<Label>,
    date: Id<Label>,
    table: Id<Table<PlaceModel>>,
}

const PLACE_MIN_CHARS: f32 = 16.0;

impl WorldPage {
    pub fn build(ui: &mut Ui, stack: Id<SidebarStack>) -> WorldPage {
        let p = page(ui, stack);
        let head = ui.add(p, Container::new(), Layout::column().gap(Space::Xs));
        let time = ui.add(head, Label::new(""), Layout::default());
        role(ui, time, TextRole::Heading);
        let date = ui.add(head, Label::new("").tone(Tone::Muted), Layout::default());
        let menu = Menu::new(vec![
            MenuItem::new("Move &up", Command::MoveUp),
            MenuItem::new("Move &down", Command::MoveDown),
            MenuItem::separator(),
            MenuItem::new("&Remove…", Command::Delete),
        ]);
        let table = ui.add(
            p,
            Table::new(
                vec![
                    Column::new("Place")
                        .width(ColumnWidth::Fr(1.0))
                        .min_chars(PLACE_MIN_CHARS),
                    Column::new("Time").width(ColumnWidth::Auto).numeric(true),
                    Column::new("Offset").width(ColumnWidth::Auto),
                    Column::new("Day").width(ColumnWidth::Auto),
                ],
                PlaceModel::default(),
            )
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        ui.update(table, |t| {
            t.set_empty(Some(
                Empty::new("No places yet").hint("Choose Add place to follow another time zone."),
            ))
        });
        WorldPage { time, date, table }
    }

    pub fn table(&self) -> Id<Table<PlaceModel>> {
        self.table
    }

    pub fn refresh(&self, ui: &mut Ui, cx: &Ctx<'_>) {
        let fmt = cx.cfg.time_format();
        let seconds = cx.cfg.clock.seconds;
        let here = cx.now.to_zoned(cx.local.clone());
        let t = moment::clock_text(
            u8::try_from(here.hour()).unwrap_or(0),
            u8::try_from(here.minute()).unwrap_or(0),
            u8::try_from(here.second()).unwrap_or(0),
            fmt,
            seconds,
        );
        let d = moment::date_text(cx.now, cx.local);
        ui.update(self.time, |l| l.set_text(t));
        ui.update(self.date, |l| l.set_text(d));
        let rows: Vec<PlaceRow> = cx
            .state
            .places
            .iter()
            .map(|name| PlaceRow {
                key: key_of(name),
                zone: name.clone(),
                place: place_name(name),
                view: TimeZone::get(name)
                    .ok()
                    .map(|z| moment::place_view(cx.now, cx.local, &z, fmt, seconds)),
            })
            .collect();
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| m.rows = rows);
        }
    }

    pub fn selected(&self, ui: &Ui) -> Option<String> {
        let t = ui.get(self.table)?;
        let key = t.cursor_key()?;
        t.model()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.zone.clone())
    }

    pub fn select(&self, ui: &mut Ui, zone: &str) {
        ui.update(self.table, |t| t.select_keys(&[key_of(zone)]));
    }
}

fn place_name(zone: &str) -> String {
    let city = zones::city_of(zone);
    match zone.split_once('/') {
        Some((area, _)) => format!("{city}, {}", area.replace('_', " ")),
        None => city,
    }
}

pub struct ZoneModel {
    zones: Rc<Vec<Zone>>,
    shown: Vec<Found>,
}

impl TableModel for ZoneModel {
    fn len(&self) -> usize {
        self.shown.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.zone(row).map_or(0, |z| key_of(&z.name))
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(z) = self.zone(row) else {
            return Cell::text("");
        };
        match column {
            0 => Cell::text(&z.city).marks(
                self.shown
                    .get(row)
                    .map(|f| f.marks.clone())
                    .unwrap_or_default(),
            ),
            1 => Cell::text(&z.area).tone(Tone::Muted),
            _ => Cell::text(&z.note).tone(Tone::Muted),
        }
    }
}

impl ZoneModel {
    fn zone(&self, row: usize) -> Option<&Zone> {
        self.shown.get(row).and_then(|f| self.zones.get(f.item))
    }
}

pub struct Chooser {
    zones: Rc<Vec<Zone>>,
    finder: Finder,
    search: Option<Id<SearchField>>,
    table: Option<Id<Table<ZoneModel>>>,
    selected: Option<String>,
}

pub type SharedChooser = Rc<RefCell<Chooser>>;

impl Chooser {
    pub fn new(zones: Rc<Vec<Zone>>) -> SharedChooser {
        let mut finder = Finder::new();
        for z in zones.iter() {
            finder.add([
                (Field::Title, z.city.as_str()),
                (Field::Keywords, z.area.as_str()),
                (Field::Description, z.note.as_str()),
                (Field::Crumb, z.name.as_str()),
            ]);
        }
        Rc::new(RefCell::new(Chooser {
            zones,
            finder,
            search: None,
            table: None,
            selected: None,
        }))
    }

    pub fn search_id(&self) -> Option<rot_ui::WidgetId> {
        self.search.map(|s| s.id())
    }

    pub fn table_id(&self) -> Option<rot_ui::WidgetId> {
        self.table.map(|t| t.id())
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn select_key(&mut self, key: Option<u64>) {
        self.selected = key
            .and_then(|k| self.zone_of_key(k))
            .map(|z| z.name.clone());
    }

    pub fn name_of_key(&self, key: u64) -> Option<String> {
        self.zone_of_key(key).map(|z| z.name.clone())
    }

    fn zone_of_key(&self, key: u64) -> Option<&Zone> {
        self.zones.iter().find(|z| key_of(&z.name) == key)
    }

    pub fn apply_filter(&mut self, dui: &mut Ui) {
        let (Some(s), Some(t)) = (self.search, self.table) else {
            return;
        };
        let needle = dui.get(s).map(|s| s.value().to_owned()).unwrap_or_default();
        let shown = self.finder.run(&needle);

        self.selected = shown
            .first()
            .and_then(|f| self.zones.get(f.item))
            .map(|z| z.name.clone());
        if let Some(t) = dui.get_mut(t) {
            t.update(|m| m.shown = shown);
            t.select_row(0);
        }
    }
}

pub const ADD: u32 = 1;
pub const CANCEL: u32 = 0;

pub fn chooser_dialog(shared: &SharedChooser) -> DialogSpec {
    let sh = shared.clone();
    DialogSpec::new(
        "Add a place",
        DialogBody::Custom(Box::new(move |ui, body| {
            let zones = sh.borrow().zones.clone();
            let search = ui.add(
                body,
                SearchField::new().placeholder("Search places..."),
                Layout::default(),
            );
            let shown = sh.borrow().finder.run("");
            let table = ui.add(
                body,
                Table::new(
                    vec![
                        Column::new("City").chars(25.0),
                        Column::new("Region").chars(22.0),
                        Column::new("Detail").width(ColumnWidth::Fr(1.0)),
                    ],
                    ZoneModel { zones, shown },
                )
                .visible_rows(12),
                Layout::default().grow(1.0).align_self(Align::Stretch),
            );
            ui.update(table, |t| t.select_row(0));
            let mut c = sh.borrow_mut();
            c.search = Some(search);
            c.table = Some(table);
            c.selected = c.zones.first().map(|z| z.name.clone());
            ui.set_focus(Some(search.id()));
        })),
    )
    .width(DialogWidth::Wide)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(ADD, "Add place", ButtonRole::Primary))
}
