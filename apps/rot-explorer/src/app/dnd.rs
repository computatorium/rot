use crate::cmd::Command;
use rot_ui::{ClipData, DragIcon, DropInfo, Point};

use super::*;

enum Dest {
    Dir(PathBuf),
    Trash,
}

impl Explorer {
    fn key_at(&self, ui: &Ui, p: &Pane, at: Point) -> Option<u64> {
        if p.view == View::Icons {
            ui.get(p.grid).and_then(|g| g.key_at(at.x, at.y))
        } else {
            ui.get(p.table).and_then(|t| t.key_at(at.x, at.y))
        }
    }

    fn set_drop_key(ui: &mut Ui, p: &Pane, key: Option<u64>) {
        ui.update(p.table, |t| t.set_drop_key(key));
        ui.update(p.grid, |g| g.set_drop_key(key));
    }

    pub(super) fn drag_started(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            return;
        }
        let items = self.selected(ui);
        let Some(first) = items.first() else { return };
        let paths: Vec<PathBuf> = items.iter().map(|i| i.path.clone()).collect();
        let label = match items.as_slice() {
            [one] => one.name.clone(),
            many => fmt::count(many.len(), "item", "items"),
        };
        let size = ui.theme().metrics.icon_md as u32;
        let image = self
            .cur
            .rows
            .borrow()
            .icon(first)
            .and_then(|chain| chain.split(';').find_map(|n| rot_ui::icon(n, size)));
        let data: ClipData = clipboard::drag_offer(&paths);
        ui.start_drag(
            self.cur.view_id(),
            data,
            DragActions::ALL,
            DragIcon { label, image },
        );
    }

    pub(super) fn drag_over(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, at: Point) {
        if w == self.sidebar.id() {
            let target = match self.drop_dest(ui, w, at) {
                Some(Dest::Dir(d)) => Some(d),
                _ => None,
            };
            self.spring_to(ui, target);
            return;
        }
        let (key, target) = {
            let Some(p) = self.pane_ref(w) else { return };
            let found = self.key_at(ui, p, at);
            let key = found.filter(|k| p.rows.borrow().item_of(*k).is_some_and(|i| i.is_dir));
            let target = key.and_then(|k| p.rows.borrow().item_of(k).map(|i| i.path.clone()));
            (key, target)
        };
        let Some(p) = self.pane_ref(w) else { return };
        Self::set_drop_key(ui, p, key);
        self.spring_to(ui, target);
    }

    fn spring_to(&mut self, ui: &mut Ui, target: Option<PathBuf>) {
        if self.spring.as_ref().map(|s| &s.path) == target.as_ref() {
            return;
        }
        self.spring_token += 1;
        self.spring = target.map(|path| Spring {
            path,
            token: self.spring_token,
        });
        if let (Some(s), Some(waker)) = (&self.spring, &self.waker) {
            let ms = ui.theme().tokens.motion.spring_ms;
            waker.send_after(
                Duration::from_millis(u64::from(ms)),
                Msg::Spring { token: s.token },
            );
        }
    }

    pub(super) fn spring_fired(&mut self, ui: &mut Ui, token: u64) {
        let Some(s) = self.spring.take_if(|s| s.token == token) else {
            return;
        };
        self.drag_left(ui);
        self.go(ui, Loc::Dir(s.path), true);
    }

    pub(super) fn drag_left(&mut self, ui: &mut Ui) {
        self.spring = None;
        if let Some(t) = self.tabs.get(self.tab) {
            for p in t.slots.iter().flatten() {
                Self::set_drop_key(ui, p, None);
            }
        }
        Self::set_drop_key(ui, &self.cur, None);
    }

    fn pane_ref(&self, w: rot_ui::WidgetId) -> Option<&Pane> {
        if self.cur.owns(w) {
            return Some(&self.cur);
        }
        self.tabs
            .get(self.tab)?
            .slots
            .iter()
            .flatten()
            .find(|p| p.owns(w))
    }

    fn drop_dest(&self, ui: &Ui, w: rot_ui::WidgetId, at: Point) -> Option<Dest> {
        if w == self.sidebar.id() {
            let i = ui.get(self.sidebar).and_then(|l| l.index_at(at.y))?;
            return match self.places.get(i).map(|p| &p.goto) {
                Some(Goto::Loc(Loc::Dir(d))) => Some(Dest::Dir(d.clone())),
                Some(Goto::Loc(Loc::Trash)) => Some(Dest::Trash),
                _ => None,
            };
        }
        let folder = self.key_at(ui, &self.cur, at).and_then(|k| {
            let rows = self.cur.rows.borrow();
            rows.item_of(k).filter(|i| i.is_dir).map(|i| i.path.clone())
        });
        folder
            .or_else(|| self.cur_dir().map(Path::to_path_buf))
            .map(Dest::Dir)
    }

    pub(super) fn dropped(
        &mut self,
        ui: &mut Ui,
        w: rot_ui::WidgetId,
        data: &ClipData,
        info: DropInfo,
    ) {
        self.drag_left(ui);
        let paths = data
            .produce(crate::pane::URI_LIST)
            .map(|b| rot_ui::uri_list_paths(&b))
            .unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        let Some(dest) = self.drop_dest(ui, w, info.at) else {
            self.say(ui, "Drop files onto a folder to copy or move them there.");
            return;
        };
        let dir = match dest {
            Dest::Trash => {
                self.enqueue(ui, Task::Trash(paths));
                return;
            }
            Dest::Dir(d) => d,
        };
        let srcs: Vec<PathBuf> = paths.into_iter().filter(|p| !dir.starts_with(p)).collect();
        if srcs.is_empty() {
            self.say(ui, "A folder cannot be dropped into itself.");
            return;
        }
        match info.action {
            DragAction::Copy => self.enqueue(ui, Task::Copy { srcs, dest: dir }),
            DragAction::Move => self.drop_move(ui, srcs, dir),
            DragAction::Ask => {
                self.drop_ask = Some((srcs, dir));
                let menu = Menu::new(vec![
                    MenuItem::new("Copy here", Command::DropCopy),
                    MenuItem::new("Move here", Command::DropMove),
                ]);
                ui.open_menu_at(info.at, menu, false);
            }
        }
    }

    fn drop_move(&mut self, ui: &mut Ui, srcs: Vec<PathBuf>, dir: PathBuf) {
        if srcs.iter().all(|s| s.parent() == Some(dir.as_path())) {
            self.say(ui, "The items are already in that folder.");
            return;
        }
        self.enqueue(ui, Task::Move { srcs, dest: dir });
    }

    pub(super) fn drop_chosen(&mut self, ui: &mut Ui, mv: bool) {
        let Some((srcs, dir)) = self.drop_ask.take() else {
            return;
        };
        if mv {
            self.drop_move(ui, srcs, dir);
        } else {
            self.enqueue(ui, Task::Copy { srcs, dest: dir });
        }
    }
}
