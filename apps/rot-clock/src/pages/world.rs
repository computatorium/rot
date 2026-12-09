//! World clocks: the local time big at the top, then a table of places.

use std::cell::RefCell;
use std::rc::Rc;

use jiff::tz::TimeZone;
use rot_ui::{
    Align, ButtonRole, Cell, Column, ColumnWidth, Container, DialogBody, DialogButton, DialogSpec,
    DialogWidth, Id, Label, Layout, Menu, MenuItem, SearchField, SidebarStack, Space, Table,
    TableModel, TextRole, Tone, Ui,
};

use super::{Ctx, key_of, page, role};
use crate::moment::{self, PlaceView};
use crate::zones::{self, Zone};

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

impl WorldPage {
    pub fn build(ui: &mut Ui, stack: Id<SidebarStack>) -> WorldPage {
        let p = page(ui, stack);
        let head = ui.add(p, Container::new(), Layout::column().gap(Space::Xs));
        let time = ui.add(head, Label::new(""), Layout::default());
        role(ui, time, TextRole::Heading);
        let date = ui.add(head, Label::new("").tone(Tone::Muted), Layout::default());
        let menu = Menu::new(vec![
            MenuItem::new("Move &up", "move_up"),
            MenuItem::new("Move &down", "move_down"),
            MenuItem::separator(),
            MenuItem::new("&Remove…", "delete"),
        ]);
        let table = ui.add(
            p,
            Table::new(
                vec![
                    Column::new("Place").chars(30.0),
                    Column::new("Time").chars(18.0).numeric(true),
                    Column::new("Offset").chars(25.0),
                    Column::new("Day").chars(12.0),
                ],
                PlaceModel::default(),
            )
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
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

    /// The zone name of the row under the cursor.
    pub fn selected(&self, ui: &Ui) -> Option<String> {
        let t = ui.get(self.table)?;
        let key = t.cursor_key()?;
        t.model()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.zone.clone())
    }

    /// Put the cursor on a zone (after a move).
    pub fn select(&self, ui: &mut Ui, zone: &str) {
        if let Some(t) = ui.get_mut(self.table) {
            t.select_keys(&[key_of(zone)]);
        }
    }
}

/// `Paris, Europe`.
fn place_name(zone: &str) -> String {
    let city = zones::city_of(zone);
    match zone.split_once('/') {
        Some((area, _)) => format!("{city}, {}", area.replace('_', " ")),
        None => city,
    }
}

// ── the zone chooser ───────────────────────────────────────────────────────

pub struct ZoneModel {
    zones: Rc<Vec<Zone>>,
    shown: Vec<usize>,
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
            0 => Cell::text(&z.city),
            1 => Cell::text(&z.area).tone(Tone::Muted),
            _ => Cell::text(&z.note).tone(Tone::Muted),
        }
    }
}

impl ZoneModel {
    fn zone(&self, row: usize) -> Option<&Zone> {
        self.shown.get(row).and_then(|i| self.zones.get(*i))
    }
}

/// The open "Add a place" dialog: its widgets and the zone under the cursor.
pub struct Chooser {
    zones: Rc<Vec<Zone>>,
    search: Option<Id<SearchField>>,
    table: Option<Id<Table<ZoneModel>>>,
    selected: Option<String>,
}

pub type SharedChooser = Rc<RefCell<Chooser>>;

impl Chooser {
    pub fn new(zones: Rc<Vec<Zone>>) -> SharedChooser {
        Rc::new(RefCell::new(Chooser {
            zones,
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

    /// The cursor moved to the zone with this table key.
    pub fn select_key(&mut self, key: Option<u64>) {
        self.selected = key
            .and_then(|k| self.zone_of_key(k))
            .map(|z| z.name.clone());
    }

    /// The zone name of a row key (an activated row).
    pub fn name_of_key(&self, key: u64) -> Option<String> {
        self.zone_of_key(key).map(|z| z.name.clone())
    }

    fn zone_of_key(&self, key: u64) -> Option<&Zone> {
        self.zones.iter().find(|z| key_of(&z.name) == key)
    }

    /// Narrow the table to the search text; runs on the dialog's own Ui.
    pub fn apply_filter(&mut self, dui: &mut Ui) {
        let (Some(s), Some(t)) = (self.search, self.table) else {
            return;
        };
        let needle = dui.get(s).map(|s| s.value().to_owned()).unwrap_or_default();
        let shown = zones::filter(&self.zones, &needle);
        // The first match is under the cursor, so Add place takes it.
        self.selected = shown
            .first()
            .and_then(|i| self.zones.get(*i))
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
                SearchField::new().placeholder("City, country or region"),
                Layout::default(),
            );
            let shown = (0..zones.len()).collect();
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
            if let Some(t) = ui.get_mut(table) {
                t.select_row(0);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_read_as_city_and_region() {
        assert_eq!(place_name("Europe/Paris"), "Paris, Europe");
        assert_eq!(
            place_name("America/Argentina/Buenos_Aires"),
            "Buenos Aires, America"
        );
        assert_eq!(place_name("UTC"), "UTC");
    }

    #[test]
    fn the_chooser_remembers_the_zone_under_the_cursor() {
        let zones = Rc::new(zones::parse(
            "Z Europe/Paris 0 - LMT\nZ Asia/Tokyo 9 - JST\n",
            "",
        ));
        let c = Chooser::new(zones);
        c.borrow_mut().select_key(Some(key_of("Asia/Tokyo")));
        assert_eq!(c.borrow().selected(), Some("Asia/Tokyo"));
        assert_eq!(
            c.borrow().name_of_key(key_of("Europe/Paris")).as_deref(),
            Some("Europe/Paris")
        );
        c.borrow_mut().select_key(None);
        assert_eq!(c.borrow().selected(), None);
    }
}
