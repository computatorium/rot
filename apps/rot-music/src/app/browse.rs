use rot_ui::StatusReport as _;
use rot_ui::standard::Configured as _;
use std::sync::Arc;

use rot_core::fmt::{bytes, count, duration};
use rot_ui::{ListRow, Menu, MenuItem, SortDir, Ui};

use super::{
    BUILTINS, Browse, Builtin, Entry, FACET_SLOTS, HIGH_RATING, Music, Page, RECENT_LIMIT, Scope,
};
use crate::cmd::{Command, Param};
use crate::collect::dupes;
use crate::field::{FIELDS, Field};
use crate::library::{Library, TrackId};
use crate::models::AlbumModel;
use crate::msg::Computed;
use crate::playlist::{self};
use crate::query::{self, Expr};
use crate::view::{self, Facet, Sort, totals};

const MISSING_TAGS: &str = "missing:artist | missing:album | missing:year | missing:genre";

fn expr(text: &str) -> Expr {
    query::parse(text).unwrap_or(Expr::All)
}

pub fn compute(lib: &Library, ranks: &[u32], b: &Browse) -> Computed {
    let (scope, query, facets, sort, limit, generation) =
        (&b.scope, &b.query, &b.facets, b.sort, b.limit, b.generation);
    let base: Vec<u32> = match scope {
        Scope::All => view::select(lib, query, &[]),
        Scope::Expr(e) => view::select(lib, &Expr::And(vec![e.clone(), query.clone()]), &[]),
        Scope::Duplicates => {
            let all: Vec<u32> = (0..lib.len() as u32).collect();
            dupes::find(lib, &all)
                .into_iter()
                .flatten()
                .filter(|id| lib.track(TrackId(*id)).is_some_and(|t| query.matches(&t)))
                .collect()
        }
        Scope::Ids(ids) => ids
            .iter()
            .copied()
            .filter(|id| lib.track(TrackId(*id)).is_some_and(|t| query.matches(&t)))
            .collect(),
    };
    let mut buckets = Vec::new();
    for k in 0..facets.len() {
        let upstream = facets.get(..k).unwrap_or(&[]);
        let rows = view::narrow(lib, &base, upstream);
        buckets.push(
            facets
                .get(k)
                .map(|f| view::buckets(lib, &rows, f.field))
                .unwrap_or_default(),
        );
    }
    let mut rows = view::narrow(lib, &base, facets);
    view::sort(lib, &mut rows, ranks, sort);
    if let Some(n) = limit {
        rows.truncate(n);
    }
    Computed {
        generation,
        rows,
        buckets,
    }
}

impl Music {
    pub(super) fn apply_chrome(&mut self, ui: &mut Ui) {
        let order: Vec<usize> = self
            .columns
            .iter()
            .map(|f| f.index())
            .chain((0..FIELDS.len()).filter(|i| !self.columns.iter().any(|f| f.index() == *i)))
            .collect();
        ui.update(self.ids.tracks, |t| t.set_column_order(&order));
        let sort = self.browse.sort;
        ui.update(self.ids.tracks, |t| {
            t.set_sort(Some((
                sort.field.index(),
                if sort.descending {
                    SortDir::Desc
                } else {
                    SortDir::Asc
                },
            )))
        });
        let (facets, sidebar) = (self.cfg.view.facets_shown, self.cfg.view.sidebar_shown);
        ui.set_hidden(self.ids.facets_row, !facets);
        ui.update(self.ids.body, |b| b.set_collapsed(!sidebar));
        self.apply_facet_slots(ui);
    }

    pub(super) fn apply_facet_slots(&mut self, ui: &mut Ui) {
        let fields = self.cfg.facets();
        for slot in 0..FACET_SLOTS {
            let Some((label, table, col)) = self.ids.facets.get(slot).copied() else {
                continue;
            };
            let field = fields.get(slot).copied();
            ui.set_hidden(col, field.is_none());
            if let Some(f) = field {
                let (title, all) = (f.info().title, format!("All {}", f.info().title));
                ui.update(label, |l| l.set_text(title));
                ui.update(table, |t| t.update(|m| m.all_label = all));
            }
        }
        let old: Vec<Facet> = std::mem::take(&mut self.browse.facets);
        self.browse.facets = fields
            .iter()
            .map(|f| Facet {
                field: *f,
                chosen: old
                    .iter()
                    .find(|o| o.field == *f)
                    .map(|o| o.chosen.clone())
                    .unwrap_or_default(),
            })
            .collect();
    }

    pub(super) fn reload_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<crate::config::Config>(texts);
        let problem = rot_ui::standard::problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        let columns = self.cfg.columns();
        if columns != self.columns {
            self.columns = columns;
            self.sync_columns(ui);
        }
        self.apply_chrome(ui);
        self.apply_player_config(ui, &old);
        self.quality_index = rot_plex::AUDIO_QUALITIES
            .iter()
            .position(|(q, _)| *q == self.cfg.quality())
            .unwrap_or(0);
        self.refresh_menus(ui);
        if old.library.folders != self.cfg.library.folders
            || old.library.watch != self.cfg.library.watch
        {
            self.rescan(ui);
        }
        self.refresh_view(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }

    fn sync_columns(&mut self, ui: &mut Ui) {
        let shown = self.columns.clone();
        ui.update(self.ids.tracks, |t| {
            let mut changed = false;
            for (i, info) in FIELDS.iter().enumerate() {
                changed |= t.set_column_visible(i, shown.contains(&info.field));
            }
            changed
        });
    }

    pub(super) fn read_columns(&mut self, ui: &mut Ui) {
        let Some(t) = ui.get(self.ids.tracks) else {
            return;
        };
        let cols = t.columns();
        let shown: Vec<Field> = t
            .column_order()
            .iter()
            .filter(|i| cols.get(**i).is_some_and(|c| c.visible))
            .filter_map(|i| Field::at(*i))
            .collect();
        if shown == self.columns || shown.is_empty() {
            return;
        }
        self.columns = shown.clone();
        let list = toml::Value::Array(
            shown
                .iter()
                .map(|f| toml::Value::String(f.info().key.to_owned()))
                .collect(),
        );
        if let Err(e) = self.component.set_value("view.columns", list) {
            self.problem(ui, format!("Cannot save the columns: {e:#}"));
        }
        self.refresh_menus(ui);
    }

    pub(super) fn toggle_column(&mut self, ui: &mut Ui, f: Field) {
        let mut shown = self.columns.clone();
        if let Some(p) = shown.iter().position(|c| *c == f) {
            if shown.len() > 1 {
                shown.remove(p);
            }
        } else {
            shown.push(f);
        }
        self.columns = shown;
        self.sync_columns(ui);
        self.read_columns(ui);
    }

    pub(super) fn refresh_menus(&mut self, ui: &mut Ui) {
        let (columns, quality) = (self.columns.clone(), self.quality_index);
        let (repeat, shuffle) = (self.props.loop_playlist, self.shuffle);
        let (facets, artwork, sidebar, mini) = (
            self.cfg.view.facets_shown,
            self.cfg.view.artwork,
            self.cfg.view.sidebar_shown,
            self.mini,
        );
        let targets = self.target_menu();
        ui.update(self.ids.bar, |b| {
            b.set_submenu("columns", &crate::menus::columns(&columns));
            if let Some(m) = b.menu_mut(crate::menus::PLAYBACK) {
                m.items = crate::menus::playback(repeat, shuffle);
            }
            b.set_submenu("playlists", &targets);
            b.set_checked(Command::ToggleFacets.name(), facets);
            b.set_checked(Command::ToggleArtwork.name(), artwork);
            b.set_checked(Command::ToggleSidebar.name(), sidebar);
            b.set_checked(Command::ToggleMini.name(), mini);
            b.set_submenu("quality", &crate::menus::qualities(quality));
            true
        });
    }

    fn target_menu(&self) -> Menu {
        let items: Vec<MenuItem> = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let name = match e {
                    Entry::Saved(n) => n.clone(),
                    Entry::PlexPlaylist { title, .. } => format!("{title} (Plex)"),
                    _ => String::new(),
                };
                MenuItem::new(name.replace('&', "&&"), Param::AddTo(i).name())
            })
            .collect();
        if items.is_empty() {
            Menu::new(vec![MenuItem::new("(no playlists)", "").disabled()])
        } else {
            Menu::new(items)
        }
    }

    pub(super) fn rebuild_nav(&mut self, ui: &mut Ui) {
        let mut entries: Vec<Entry> = Vec::new();
        let mut rows: Vec<ListRow> = Vec::new();
        for (i, c) in self.corpora.iter().enumerate() {
            rows.push(
                ListRow::new(c.name.clone())
                    .icon(c.source.icon())
                    .detail(c.lib.len().to_string()),
            );
            entries.push(Entry::Library(i));
        }
        rows.push(
            ListRow::new("Queue")
                .icon("view-list-symbolic")
                .detail(self.queue.len().to_string()),
        );
        entries.push(Entry::Queue);
        for (b, label, icon) in BUILTINS {
            rows.push(ListRow::new(label).icon(icon));
            entries.push(Entry::Builtin(b));
        }
        for name in &self.saved {
            rows.push(ListRow::new(name.clone()).icon("media-playlist-consecutive-symbolic"));
            entries.push(Entry::Saved(name.clone()));
        }
        for (i, s) in self.smart.iter().enumerate() {
            rows.push(ListRow::new(s.name.clone()).icon("system-search"));
            entries.push(Entry::Smart(i));
        }
        for (corpus, md) in &self.plex_playlists {
            rows.push(
                ListRow::new(md.title.clone())
                    .icon("media-playlist-consecutive-symbolic")
                    .caption("Plex"),
            );
            entries.push(Entry::PlexPlaylist {
                corpus: *corpus,
                key: md.rating_key.clone(),
                title: md.title.clone(),
            });
        }
        self.targets = entries
            .iter()
            .filter(|e| matches!(e, Entry::Saved(_) | Entry::PlexPlaylist { .. }))
            .cloned()
            .collect();
        let at = entries.iter().position(|e| *e == self.current_entry());
        self.entries = entries;
        ui.update(self.ids.nav, |l| {
            l.set_rows(rows);
            l.set_value(at)
        });
        self.refresh_menus(ui);
    }

    fn current_entry(&self) -> Entry {
        self.entries
            .get(self.entry)
            .cloned()
            .unwrap_or(Entry::Library(0))
    }

    pub(super) fn show_page(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        ui.set_hidden(self.ids.library_page, page != Page::Library);
        let art = self.cfg.view.artwork;
        ui.set_hidden(self.ids.tracks, art);
        ui.set_hidden(self.ids.artwork, !art);
        ui.set_hidden(self.ids.queue_page, page != Page::Queue);
        ui.set_hidden(self.ids.searchbar, page != Page::Library || self.mini);
        let facets = self.cfg.view.facets_shown && page == Page::Library && !self.mini;
        ui.set_hidden(self.ids.facets_row, !facets);
        let target: rot_ui::WidgetId = match page {
            Page::Library if self.cfg.view.artwork => self.ids.artwork.into(),
            Page::Library => self.ids.tracks.into(),
            Page::Queue => self.ids.queue.into(),
        };
        ui.set_focus(Some(target));
        self.update_selection_status(ui);
    }

    pub(super) fn select_entry(&mut self, ui: &mut Ui, index: usize) {
        let Some(entry) = self.entries.get(index).cloned() else {
            return;
        };
        self.entry = index;
        match &entry {
            Entry::Queue => {
                self.show_page(ui, Page::Queue);
                return;
            }
            Entry::Library(i) => self.open_scope(ui, *i, Scope::All, None, None),
            Entry::Builtin(b) => self.open_builtin(ui, *b),
            Entry::Saved(name) => {
                let entries = playlist::load_saved(name);
                let lib = self.corpora.first().map(|c| c.lib.clone());
                let ids = lib
                    .map(|l| ids_for_targets(&l, entries.iter().map(|e| e.target.as_str())))
                    .unwrap_or_default();
                self.open_scope(ui, 0, Scope::Ids(ids), Some(Sort::default()), None);
            }
            Entry::Smart(i) => {
                if let Some(s) = self.smart.get(*i).cloned() {
                    let sort = Sort {
                        field: Field::from_key(&s.sort).unwrap_or(Field::AlbumArtist),
                        descending: s.descending,
                    };
                    self.open_scope(ui, 0, Scope::Expr(expr(&s.query)), Some(sort), None);
                }
            }
            Entry::PlexPlaylist { corpus, key, title } => {
                self.load_plex_playlist(ui, *corpus, key.clone(), title.clone());
                return;
            }
        }
        self.show_page(ui, Page::Library);
    }

    pub(super) fn open_scope(
        &mut self,
        ui: &mut Ui,
        corpus: usize,
        scope: Scope,
        sort: Option<Sort>,
        limit: Option<usize>,
    ) {
        self.browse.corpus = corpus;
        self.browse.scope = scope;
        self.browse.limit = limit;
        self.browse.sort = sort.unwrap_or(Sort {
            field: self.cfg.sort_field(),
            descending: self.cfg.view.sort_descending,
        });
        for f in &mut self.browse.facets {
            f.chosen.clear();
        }
        self.refresh_view(ui);
    }

    pub(super) fn open_builtin(&mut self, ui: &mut Ui, b: Builtin) {
        match b {
            Builtin::Recent => self.open_scope(
                ui,
                0,
                Scope::All,
                Some(Sort {
                    field: Field::Added,
                    descending: true,
                }),
                Some(RECENT_LIMIT),
            ),
            Builtin::HighlyRated => {
                self.open_scope(ui, 0, Scope::Expr(expr(HIGH_RATING)), None, None)
            }
            Builtin::NeverPlayed => {
                self.open_scope(ui, 0, Scope::Expr(expr("plays:0")), None, None)
            }
            Builtin::MissingArt => {
                self.open_scope(ui, 0, Scope::Expr(expr("missing:art")), None, None)
            }
            Builtin::MissingTags => {
                self.open_scope(ui, 0, Scope::Expr(expr(MISSING_TAGS)), None, None)
            }
            Builtin::Duplicates => self.open_scope(
                ui,
                0,
                Scope::Duplicates,
                Some(Sort {
                    field: Field::Title,
                    descending: false,
                }),
                None,
            ),
        }
    }

    pub(super) fn refresh_view(&mut self, ui: &mut Ui) {
        self.browse.generation += 1;
        let Some(corpus) = self.corpora.get(self.browse.corpus) else {
            return;
        };
        let (lib, ranks) = (corpus.lib.clone(), corpus.ranks.clone());
        let b = self.browse.clone();
        let Some(w) = self.waker.clone() else {
            return;
        };
        let spawned = w.spawn_job("view", move || compute(&lib, &ranks, &b));
        if spawned.is_err() {
            self.problem(ui, "Cannot start the list job.");
        }
    }

    pub(super) fn rebuild_artwork(&mut self, ui: &mut Ui, rows: &[u32]) {
        let Some(c) = self.corpora.get(self.browse.corpus) else {
            return;
        };
        let machine = c
            .source
            .session()
            .map(|s| s.machine_id().to_owned())
            .unwrap_or_default();
        if let Ok(mut held) = self.art_sessions.lock() {
            *held = self
                .corpora
                .iter()
                .filter_map(|c| c.source.session().cloned())
                .collect();
        }
        let source = &c.source;
        let model = AlbumModel::build(c.lib.clone(), rows, Some(self.thumbs.clone()), |lib, id| {
            let path = crate::art::thumb_path(&source.art(lib, id)?, &machine);
            Some((crate::art::key(&[path.to_string_lossy().as_ref()]), path))
        });
        ui.update(self.ids.artwork, |g| g.update(|m| *m = model));
    }

    pub(super) fn on_computed(&mut self, ui: &mut Ui, c: Computed) {
        if c.generation != self.browse.generation {
            return;
        }
        let Some(corpus) = self.corpora.get(self.browse.corpus) else {
            return;
        };
        let lib = corpus.lib.clone();
        let total = c.rows.len();
        let rows = c.rows;
        if self.cfg.view.artwork {
            self.rebuild_artwork(ui, &rows);
        }
        ui.update(self.ids.tracks, |t| {
            t.update(|m| m.set(lib, rows));
            t.set_sort(None)
        });
        let sort = self.browse.sort;
        ui.update(self.ids.tracks, |t| {
            t.set_sort(Some((
                sort.field.index(),
                if sort.descending {
                    SortDir::Desc
                } else {
                    SortDir::Asc
                },
            )))
        });
        for (slot, buckets) in c.buckets.into_iter().enumerate() {
            let Some((_, table, _)) = self.ids.facets.get(slot).copied() else {
                continue;
            };
            let chosen = self
                .browse
                .facets
                .get(slot)
                .map(|f| f.chosen.clone())
                .unwrap_or_default();
            let keys: Vec<u64> = buckets
                .iter()
                .enumerate()
                .filter(|(_, b)| chosen.contains(&b.name))
                .map(|(i, _)| (i + 1) as u64)
                .collect();
            let none = keys.is_empty();
            ui.update(table, |t| {
                t.update(|m| {
                    m.items = buckets;
                    m.total = total as u32;
                    m.chosen = chosen;
                });
                if none {
                    t.select_keys(&[0])
                } else {
                    t.select_keys(&keys)
                }
            });
        }
        self.update_selection_status(ui);
        self.refresh_nav_counts(ui);
    }

    fn refresh_nav_counts(&mut self, _ui: &mut Ui) {}

    pub(super) fn facet_selected(&mut self, ui: &mut Ui, slot: usize) {
        let Some((_, table, _)) = self.ids.facets.get(slot).copied() else {
            return;
        };
        let Some(t) = ui.get(table) else { return };
        let keys = t.selected_keys();
        let chosen: std::collections::BTreeSet<String> = if keys.contains(&0) {
            Default::default()
        } else {
            keys.iter()
                .filter_map(|k| usize::try_from(*k).ok())
                .filter_map(|r| t.model().value_at(r).map(str::to_owned))
                .collect()
        };
        let Some(f) = self.browse.facets.get_mut(slot) else {
            return;
        };
        if f.chosen == chosen {
            return;
        }
        f.chosen = chosen;
        for later in self.browse.facets.iter_mut().skip(slot + 1) {
            later.chosen.clear();
        }
        self.refresh_view(ui);
    }

    pub(super) fn search_changed(&mut self, ui: &mut Ui) {
        let text = ui
            .get(self.ids.search)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        match query::parse(&text) {
            Ok(q) => {
                self.browse.query = q;
                self.browse.text = text;
                ui.update(self.ids.status, |s| s.clear_message());
                self.refresh_view(ui);
            }
            Err(e) => self.problem(ui, format!("Query: {e}")),
        }
    }

    pub(super) fn sort_requested(&mut self, ui: &mut Ui, column: usize, dir: SortDir) {
        let Some(field) = Field::at(column) else {
            return;
        };
        self.browse.sort = Sort {
            field,
            descending: dir == SortDir::Desc,
        };
        self.refresh_view(ui);
    }

    pub(super) fn selected_ids(&self, ui: &Ui) -> Vec<u32> {
        ui.get(self.ids.tracks)
            .map(|t| {
                t.selected_keys()
                    .iter()
                    .filter_map(|k| u32::try_from(*k).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn visible_ids(&self, ui: &Ui) -> Vec<u32> {
        ui.get(self.ids.tracks)
            .map(|t| t.model().rows.clone())
            .unwrap_or_default()
    }

    pub(super) fn update_selection_status(&mut self, ui: &mut Ui) {
        let (selection, total) = match self.page {
            Page::Library => {
                let Some(corpus) = self.corpora.get(self.browse.corpus) else {
                    return;
                };
                let lib: Arc<Library> = corpus.lib.clone();
                let rows = ui
                    .get(self.ids.tracks)
                    .map(|t| t.model().rows.len())
                    .unwrap_or(0);
                let picked = self.selected_ids(ui);
                let all = self.visible_ids(ui);
                let tot = totals(&lib, all);
                let line = format!(
                    "{}, {}, {}",
                    count(rows, "track", "tracks"),
                    duration(tot.secs),
                    bytes(tot.bytes)
                );
                let sel = if picked.is_empty() {
                    String::new()
                } else {
                    let t = totals(&lib, picked.iter().copied());
                    format!(
                        "{} selected, {}, {}",
                        picked.len(),
                        duration(t.secs),
                        bytes(t.bytes)
                    )
                };
                (sel, line)
            }
            Page::Queue => {
                let secs: u64 = self.queue.iter().map(|q| u64::from(q.secs)).sum();
                (
                    String::new(),
                    format!(
                        "{}, {}",
                        count(self.queue.len(), "track", "tracks"),
                        duration(secs)
                    ),
                )
            }
        };
        ui.update(self.ids.status, |s| {
            s.set_field("selection", selection);
            s.set_field("total", total)
        });
    }
}

pub fn ids_for_targets<'a>(lib: &Library, targets: impl Iterator<Item = &'a str>) -> Vec<u32> {
    let wanted: std::collections::HashMap<&str, usize> =
        targets.enumerate().map(|(i, t)| (t, i)).collect();
    let mut found: Vec<(usize, u32)> = lib
        .tracks()
        .filter_map(|t| wanted.get(t.location()).map(|i| (*i, t.id.0)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, id)| id).collect()
}
