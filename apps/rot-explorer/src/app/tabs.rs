use super::*;
use crate::cmd::Command;

const CLOSED_LIMIT: usize = 10;

impl Explorer {
    pub(super) fn swap_in(&mut self, tab: usize, slot: usize) -> bool {
        let Some(incoming) = self
            .tabs
            .get_mut(tab)
            .and_then(|t| t.slots.get_mut(slot))
            .and_then(Option::take)
        else {
            return false;
        };
        let outgoing = std::mem::replace(&mut self.cur, incoming);
        if let Some(t) = self.tabs.get_mut(self.tab) {
            let a = t.active;
            if let Some(s) = t.slots.get_mut(a) {
                *s = Some(outgoing);
            }
        }
        self.tab = tab;
        if let Some(t) = self.tabs.get_mut(tab) {
            t.active = slot;
        }
        true
    }

    pub(super) fn on_pane<R>(
        &mut self,
        ui: &mut Ui,
        rev: u64,
        f: impl FnOnce(&mut Explorer, &mut Ui) -> R,
    ) -> Option<R> {
        if self.cur.rev == rev {
            return Some(f(self, ui));
        }
        let (tab, slot) = self.tabs.iter().enumerate().find_map(|(ti, t)| {
            t.slots
                .iter()
                .position(|p| p.as_ref().is_some_and(|p| p.rev == rev))
                .map(|si| (ti, si))
        })?;
        let incoming = self
            .tabs
            .get_mut(tab)
            .and_then(|t| t.slots.get_mut(slot))
            .and_then(Option::take)?;
        let outgoing = std::mem::replace(&mut self.cur, incoming);
        let was = std::mem::replace(&mut self.foreign, true);
        let r = f(self, ui);
        self.foreign = was;
        let back = std::mem::replace(&mut self.cur, outgoing);
        if let Some(s) = self.tabs.get_mut(tab).and_then(|t| t.slots.get_mut(slot)) {
            *s = Some(back);
        }
        Some(r)
    }

    pub(super) fn adopt(&mut self, ui: &mut Ui, w: rot_ui::WidgetId) {
        if self.cur.owns(w) {
            return;
        }
        let Some(t) = self.tabs.get(self.tab) else {
            return;
        };
        let Some(slot) = t
            .slots
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| p.owns(w)))
        else {
            return;
        };
        self.activate(ui, self.tab, slot);
    }

    pub(super) fn other_dir(&self) -> Option<PathBuf> {
        let t = self.tabs.get(self.tab)?;
        t.slots.iter().flatten().find_map(|p| match &p.loc {
            Loc::Dir(d) => Some(d.clone()),
            _ => None,
        })
    }

    pub(super) fn split(&self) -> bool {
        self.tabs.get(self.tab).is_some_and(|t| t.slots.len() > 1)
    }

    pub(super) fn show_tabs(&mut self, ui: &mut Ui) {
        for (i, t) in self.tabs.iter().enumerate() {
            ui.set_hidden(t.body.id(), i != self.tab);
        }
        let (many, at) = (self.tabs.len() > 1, self.tab);
        ui.set_hidden(self.tabs_bar.id(), !many);
        ui.update(self.tabs_bar, |t| t.set_value(at));
    }

    pub(super) fn sync_menus(&mut self, ui: &mut Ui) {
        let (view, sort, show) = (self.cur.view, self.cur.sort, self.cur.show_hidden);
        let (shown, split) = (self.cur.shown.clone(), self.split());
        ui.update(self.tools, |t| {
            let a = t.set_checked(Command::ViewList.name(), view != View::Icons);
            let b = t.set_checked(Command::ViewIcons.name(), view == View::Icons);
            a | b
        });
        ui.update(self.menu, |m| {
            m.set_checked(&format!("view.{}", view.name()), true);
            m.set_checked(&format!("sort.{}", sort.column), true);
            m.set_checked(if sort.desc { "sort.desc" } else { "sort.asc" }, true);
            m.set_checked(Command::FoldersFirst.name(), sort.folders_first);
            m.set_checked(&format!("group.{}", sort.group.name()), true);
            m.set_checked(Command::Hidden.name(), show);
            m.set_checked(Command::PaneToggle.name(), split);
            for i in 0..COLUMN_TITLES.len() {
                let on = u8::try_from(i).is_ok_and(|i| shown.contains(&i));
                m.set_checked(&format!("col.{i}"), on);
            }
            true
        });
    }

    pub(super) fn activate(&mut self, ui: &mut Ui, tab: usize, slot: usize) {
        if !self.swap_in(tab, slot) {
            return;
        }
        self.show_tabs(ui);
        self.refresh_chrome(ui);
        self.sync_sidebar(ui);
        self.sync_menus(ui);
        let filter = self.cur.rows.borrow().filter().to_string();
        ui.update(self.search, |s| s.set_value(filter));
        self.update_status(ui);
        self.sync_views(ui);
        ui.set_focus(Some(self.cur.view_id()));
    }

    fn fresh_pane(&mut self, ui: &mut Ui, parent: rot_ui::WidgetId, loc: Loc) -> Pane {
        let shared = Shared {
            thumbs: self.thumbs.clone(),
            thumbs_on: self.thumbs_on.clone(),
        };
        let sort = SortSpec {
            column: self.cfg.sort_column(),
            desc: self.cfg.explorer.sort_desc,
            folders_first: self.cfg.explorer.folders_first,
            group: self.cfg.group(),
            today: crate::model::today(),
        };
        let spec = Spec {
            loc,
            view: self.cfg.view(),
            sort,
            shown: self.cfg.columns(),
            show_hidden: self.cur.show_hidden,
        };
        Pane::build(ui, parent, &self.cfg, &shared, spec)
    }

    pub(super) fn new_tab(&mut self, ui: &mut Ui, loc: Loc) {
        let body = ui.add(
            self.content,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let pane = self.fresh_pane(ui, body.id(), loc);
        let at = self.tab + 1;
        let title = loc_title(&pane.loc);
        self.tabs.insert(
            at,
            Tab {
                body,
                sep: None,
                slots: vec![Some(pane)],
                active: 0,
            },
        );
        ui.update(self.tabs_bar, |t| t.insert(at, title));
        self.activate(ui, at, 0);
        self.recall_view(ui);
        self.load(ui);
        self.sync_menus(ui);
    }

    pub(super) fn open_tab(&mut self, ui: &mut Ui) {
        let loc = if self.cfg.explorer.new_tab_here {
            self.cur.loc.clone()
        } else {
            Loc::Dir(self.env.home.clone())
        };
        self.new_tab(ui, loc);
    }

    pub(super) fn close_tab(&mut self, ui: &mut Ui, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return;
        }
        if i == self.tab {
            let j = if i + 1 < self.tabs.len() {
                i + 1
            } else {
                i - 1
            };
            let slot = self.tabs.get(j).map_or(0, |t| t.active);
            self.activate(ui, j, slot);
        }
        if i == self.tab {
            return;
        }
        let tab = self.tabs.remove(i);
        if i < self.tab {
            self.tab -= 1;
        }
        let locs: Vec<Loc> = tab.slots.iter().flatten().map(|p| p.loc.clone()).collect();
        for p in tab.slots.iter().flatten() {
            p.stop.store(true, Ordering::Relaxed);
        }
        ui.remove(tab.body);
        self.closed.push(locs);
        let extra = self.closed.len().saturating_sub(CLOSED_LIMIT);
        self.closed.drain(..extra);
        ui.update(self.tabs_bar, |t| t.remove(i));
        self.show_tabs(ui);
    }

    pub(super) fn restore_tab(&mut self, ui: &mut Ui) {
        let Some(locs) = self.closed.pop() else {
            self.say(ui, "There is no closed tab to reopen.");
            return;
        };
        let mut it = locs.into_iter();
        let Some(first) = it.next() else { return };
        self.new_tab(ui, first);
        if let Some(second) = it.next() {
            self.open_split(ui, second);
        }
    }

    pub(super) fn step_tab(&mut self, ui: &mut Ui, forward: bool) {
        let n = self.tabs.len();
        if n < 2 {
            return;
        }
        let to = if forward {
            (self.tab + 1) % n
        } else {
            (self.tab + n - 1) % n
        };
        let slot = self.tabs.get(to).map_or(0, |t| t.active);
        self.activate(ui, to, slot);
    }

    pub(super) fn tab_moved(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.tab = if self.tab == from {
            to
        } else if from < self.tab && self.tab <= to {
            self.tab - 1
        } else if to <= self.tab && self.tab < from {
            self.tab + 1
        } else {
            self.tab
        };
    }

    pub(super) fn toggle_split(&mut self, ui: &mut Ui) {
        if self.split() {
            self.close_split(ui);
        } else {
            let loc = self.cur.loc.clone();
            self.open_split(ui, loc);
        }
    }

    fn open_split(&mut self, ui: &mut Ui, loc: Loc) {
        let Some(body) = self.tabs.get(self.tab).map(|t| t.body) else {
            return;
        };
        let sep = ui.add(body, Separator::vertical(), Layout::default());
        let pane = self.fresh_pane(ui, body.id(), loc);
        let tab = self.tab;
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        t.sep = Some(sep);
        t.slots.push(Some(pane));
        let slot = t.slots.len() - 1;
        self.activate(ui, tab, slot);
        self.recall_view(ui);
        self.load(ui);
        self.sync_menus(ui);
    }

    fn close_split(&mut self, ui: &mut Ui) {
        let Some(t) = self.tabs.get_mut(self.tab) else {
            return;
        };
        let other = usize::from(t.active == 0);
        let Some(p) = t.slots.get_mut(other).and_then(Option::take) else {
            return;
        };
        t.slots.remove(other);
        if other < t.active {
            t.active -= 1;
        }
        let sep = t.sep.take();
        p.stop.store(true, Ordering::Relaxed);
        ui.remove(p.holder);
        if let Some(s) = sep {
            ui.remove(s);
        }
        self.sync_menus(ui);
        ui.set_focus(Some(self.cur.view_id()));
    }

    pub(super) fn switch_pane(&mut self, ui: &mut Ui) {
        if !self.split() {
            return;
        }
        let Some(t) = self.tabs.get(self.tab) else {
            return;
        };
        let other = usize::from(t.active == 0);
        self.activate(ui, self.tab, other);
    }

    pub(super) fn send_to_other_pane(&mut self, ui: &mut Ui, mv: bool) {
        if self.in_trash() {
            return;
        }
        let dest = self.other_dir();
        let (srcs, Some(dest)) = (self.selected_paths(ui), dest) else {
            self.say(
                ui,
                "Split the view and select items to send to the other pane.",
            );
            return;
        };
        if !self.split() || srcs.is_empty() {
            self.say(
                ui,
                "Split the view and select items to send to the other pane.",
            );
            return;
        }
        let task = if mv {
            Task::Move { srcs, dest }
        } else {
            Task::Copy { srcs, dest }
        };
        self.enqueue(ui, task);
    }
}
