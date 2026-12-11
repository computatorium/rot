use std::path::{Path, PathBuf};

use rot_ui::StatusReport;
use rot_ui::{FileDialog, ListRow, MessageDialog, TextAreaOptions, Ui};

use crate::app::{After, Chain, Editor, OpenReq, Pending, Target};
use crate::chrome;
use crate::editorconfig::{self, Rules};
use crate::encoding::{self, Charset};
use crate::file::{self, Eol};
use crate::files;
use crate::page::{self, Disk, Init};
use crate::session;
use crate::syntax::{PLAIN, Syntax};

#[derive(Clone, Copy, Debug, Default)]
pub struct SaveOpts {
    pub overwrite: bool,
    pub lossy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Done,
    Waiting,
    Failed,
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

impl Editor {
    pub fn options_for(
        &self,
        syntax: Option<&Syntax>,
        rules: &Rules,
        indent: Option<(bool, u8)>,
        read_only: bool,
    ) -> TextAreaOptions {
        let e = &self.cfg.editor;
        let name = syntax.map(|s| s.name.as_str());
        let lang = name.and_then(|n| self.cfg.language(n));
        let builtin_tabs =
            name.is_some_and(|n| matches!(n.to_lowercase().as_str(), "makefile" | "go"));
        let rules = if e.use_editorconfig {
            *rules
        } else {
            Rules::default()
        };
        let (spaces, width) = indent.unwrap_or((
            rules
                .insert_spaces
                .or(lang.and_then(|l| l.insert_spaces()))
                .unwrap_or(!builtin_tabs && e.insert_spaces),
            rules
                .tab_width
                .or(lang.and_then(|l| l.tab_width()))
                .unwrap_or(e.tab_width),
        ));
        let wrap = if self.view.wrap_touched {
            self.view.wrap
        } else {
            lang.and_then(|l| l.wrap()).unwrap_or(self.view.wrap)
        };
        TextAreaOptions {
            mono: true,
            wrap,
            line_numbers: self.view.line_numbers,
            highlight_line: e.highlight_line,
            read_only,
            tab_width: width,
            insert_spaces: spaces,
            tab_indents: true,
            auto_indent: e.auto_indent,
            auto_close: e.auto_close_brackets,
            show_whitespace: self.view.whitespace,
            margin: e.margin,
        }
    }

    pub fn apply_options(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get(idx) else { return };
        let o = self.options_for(p.syntax.as_ref(), &p.rules, p.indent, p.read_only);
        let views = p.views;
        for v in views {
            ui.update(v, |t| t.set_options(o.clone()));
        }
    }

    pub fn apply_highlighter(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get(idx) else { return };
        let limit = usize::try_from(self.cfg.editor.highlight_max_kb).unwrap_or(0) << 10;
        let v = p.views[0];
        let len = ui.get(v).map_or(0, rot_ui::TextArea::len);
        let h = match &p.syntax {
            Some(s) if len <= limit => self.sets.highlighter(s),
            _ => None,
        };
        ui.update(v, |t| t.set_highlighter(h));
    }

    pub fn watch_dir(&mut self, dir: &Path) {
        if self.watched.contains(dir) {
            return;
        }
        if let Some(tx) = &self.watch_tx
            && tx.send(dir.to_path_buf()).is_ok()
        {
            self.watched.insert(dir.to_path_buf());
        }
    }

    pub fn start_documents(&mut self, ui: &mut Ui, targets: Vec<Target>) {
        let mut active = 0;
        if targets.is_empty() {
            if self.cfg.editor.restore_session {
                let docs = self.state.docs.clone();
                for (i, d) in docs.iter().enumerate() {
                    let mut req = OpenReq::new(Target {
                        path: PathBuf::from(&d.path),
                        line: Some(d.line),
                        col: Some(d.col),
                        top: Some(d.top),
                    });
                    req.forced = d.charset.as_deref().and_then(Charset::parse);
                    req.confirmed = true;
                    if self.open(ui, req) && i == self.state.active {
                        active = self.pages.len().saturating_sub(1);
                    }
                }
            }
        } else {
            for t in targets {
                let mut req = OpenReq::new(t);
                req.create = true;
                self.open(ui, req);
            }
            active = self.pages.len().saturating_sub(1);
        }
        if self.pages.is_empty() {
            self.new_page(ui);
            active = 0;
        }
        self.activate_tab(ui, active);
    }

    pub fn new_page(&mut self, ui: &mut Ui) -> usize {
        let n = self.next_untitled;
        self.next_untitled += 1;
        let init = self.init_for(None, n, String::new(), Charset::UTF8, Eol::Lf, None, false);
        let idx = self.add_page(ui, init);
        self.activate_tab(ui, idx);
        idx
    }

    #[allow(clippy::too_many_arguments)]
    fn init_for(
        &mut self,
        path: Option<PathBuf>,
        untitled: u32,
        text: String,
        charset: Charset,
        eol: Eol,
        stamp: Option<file::Stamp>,
        read_only: bool,
    ) -> Init {
        let syntax = self.sets.detect(path.as_deref(), first_line(&text));
        let rules = match (&path, self.cfg.editor.use_editorconfig) {
            (Some(p), true) => editorconfig::rules(p),
            _ => Rules::default(),
        };
        let options = self.options_for(syntax.as_ref(), &rules, None, read_only);
        let id = self.next_id;
        self.next_id += 1;
        Init {
            id,
            path,
            untitled,
            charset,
            eol,
            syntax,
            stamp,
            read_only,
            rules,
            options,
            text,
        }
    }

    fn add_page(&mut self, ui: &mut Ui, init: Init) -> usize {
        let p = page::build(ui, self.tabs.id(), init);
        let idx = self.pages.len();
        let title = p.title();
        let tip = p.path.as_ref().map(|x| x.display().to_string());
        if let Some(dir) = p
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
        {
            self.watch_dir(&dir);
        }
        self.pages.push(p);
        ui.update(self.tabs, |t| {
            t.insert(idx, title);
            t.set_tooltip(idx, tip)
        });
        let z = self.zoom;
        if let Some(p) = self.pages.get(idx) {
            for v in p.views {
                ui.update(v, |t| {
                    t.zoom(z);
                    false
                });
            }
        }
        self.apply_highlighter(ui, idx);
        idx
    }

    pub fn open(&mut self, ui: &mut Ui, req: OpenReq) -> bool {
        let path = std::fs::canonicalize(&req.target.path)
            .or_else(|_| std::path::absolute(&req.target.path))
            .unwrap_or_else(|_| req.target.path.clone());
        if let Some(i) = self
            .pages
            .iter()
            .position(|p| p.path.as_deref() == Some(path.as_path()))
        {
            self.activate_tab(ui, i);
            self.place(ui, i, &req.target);
            return true;
        }
        if !path.exists() && req.create {
            let mut init = self.init_for(
                Some(path.clone()),
                0,
                String::new(),
                Charset::UTF8,
                Eol::Lf,
                None,
                false,
            );
            if self.cfg.editor.use_editorconfig {
                init.eol = init.rules.eol.unwrap_or(Eol::Lf);
                init.charset = init.rules.charset.unwrap_or(Charset::UTF8);
            }
            return self.finish_open(ui, init, &req.target);
        }
        let max = u64::from(self.cfg.editor.max_file_mb);
        let loaded = match file::read(&path, req.forced, max) {
            Ok(l) => l,
            Err(e) => {
                self.state.recent.remove(&path.to_string_lossy());
                self.problem(ui, format!("{e:#}"));
                return false;
            }
        };
        let doubtful = loaded.binary || loaded.lossy;
        if doubtful && !req.confirmed {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let why = if loaded.binary {
                "looks like a binary file"
            } else {
                "has bytes that are not valid in its encoding"
            };
            let spec = MessageDialog::confirm(
                format!("Open {name}?"),
                format!("{name} {why}. It opens read-only, with unreadable bytes replaced."),
                "Open anyway",
            )
            .spec();
            let mut r = req;
            r.target.path = path;
            self.dialog(ui, spec, Pending::OpenAnyway(r));
            return false;
        }
        let init = self.init_for(
            Some(path),
            0,
            loaded.text,
            loaded.charset,
            loaded.eol,
            loaded.stamp,
            loaded.read_only || doubtful,
        );
        self.finish_open(ui, init, &req.target)
    }

    fn finish_open(&mut self, ui: &mut Ui, init: Init, at: &Target) -> bool {
        let path = init.path.clone();
        let placeholder = self.pages.len() == 1
            && self
                .pages
                .first()
                .is_some_and(|p| p.path.is_none() && !p.modified && self.page_empty(ui, 0));
        let idx = self.add_page(ui, init);
        if let Some(p) = path {
            self.state.recent.push(p.to_string_lossy().into_owned());
            self.refresh_recent(ui);
        }
        self.activate_tab(ui, idx);
        self.place(ui, idx, at);
        if placeholder {
            self.remove_page(ui, 0);
        }
        self.save_session(ui);
        true
    }

    fn page_empty(&self, ui: &Ui, idx: usize) -> bool {
        self.read_view(ui, idx, rot_ui::TextArea::is_empty)
            .unwrap_or(false)
    }

    pub fn place(&mut self, ui: &mut Ui, idx: usize, at: &Target) {
        let Some(p) = self.pages.get(idx) else { return };
        let v = p.views[0];
        let (line, col, top) = (at.line, at.col, at.top);
        ui.update(v, |t| {
            if let Some(l) = line {
                let off = t.offset_at(l.saturating_sub(1), col.unwrap_or(1).saturating_sub(1));
                t.select(off..off);
                if top.is_none() {
                    t.scroll_to(off, true);
                }
            }
            if let Some(tp) = top {
                t.set_top_line(tp);
            }
            true
        });
    }

    pub fn activate_tab(&mut self, ui: &mut Ui, idx: usize) {
        if idx >= self.pages.len() {
            return;
        }
        self.active = idx;
        ui.update(self.tabs, |t| t.set_value(idx));
        if let Some(p) = self.pages.get(idx) {
            ui.set_focus(Some(p.views[0].id()));
        }
        self.refresh_all(ui);
    }

    pub fn refresh_all(&mut self, ui: &mut Ui) {
        self.refresh_docs(ui);
        for i in 0..self.pages.len() {
            self.refresh_tab(ui, i);
        }
        self.refresh_status(ui);
    }

    pub fn refresh_docs(&mut self, ui: &mut Ui) {
        let rows: Vec<ListRow> = self
            .pages
            .iter()
            .map(|p| {
                let mut r = ListRow::new(p.title());
                if let Some(d) = p.path.as_deref().and_then(Path::parent) {
                    r = r.detail(d.display().to_string());
                }
                r
            })
            .collect();
        let active = self.active;
        ui.update(self.docs, |l| {
            let a = l.set_rows(rows);
            let b = l.set_value(Some(active));
            a | b
        });
    }

    pub fn refresh_tab(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get(idx) else { return };
        let title = p.title();
        ui.update(self.tabs, |t| t.set_title(idx, title));
    }

    pub fn refresh_title(&mut self, ui: &mut Ui) {
        let t = match self.page() {
            Some(p) => {
                let dir = p
                    .path
                    .as_deref()
                    .and_then(Path::parent)
                    .map(|d| format!(" ({})", d.display()))
                    .unwrap_or_default();
                format!("{}{dir} \u{2014} Editor", p.title())
            }
            None => "Editor".to_string(),
        };
        ui.set_title(t);
    }

    pub fn refresh_status(&mut self, ui: &mut Ui) {
        self.refresh_title(ui);
        let Some(p) = self.page() else { return };
        let (eol, charset, lang, ro) = (
            p.eol.label(),
            p.charset.label(),
            p.syntax
                .as_ref()
                .map_or(PLAIN.to_string(), |s| s.name.clone()),
            p.read_only,
        );
        let modified = p.modified;
        let info = self.read_view(ui, self.active, |t| {
            let (l, c) = t.line_col();
            let sel = t.selection();
            let chars = if sel.is_empty() {
                0
            } else {
                t.rope().byte_slice(sel).len_chars()
            };
            let o = t.options();
            (
                l,
                c,
                chars,
                o.insert_spaces,
                o.tab_width,
                t.can_undo(),
                t.can_redo(),
            )
        });
        let Some((l, c, chars, spaces, width, can_undo, can_redo)) = info else {
            return;
        };
        let pos = format!("Ln {}, Col {}", l + 1, c + 1);
        let sel = if chars > 0 {
            format!("{chars} selected")
        } else {
            String::new()
        };
        let indent = format!("{}: {width}", if spaces { "Spaces" } else { "Tabs" });
        let ro = if ro {
            "Read only".to_string()
        } else {
            String::new()
        };
        ui.update(self.status, |s| {
            let mut ch = s.set_field("pos", pos);
            ch |= s.set_field("sel", sel);
            ch |= s.set_field("indent", indent);
            ch |= s.set_field("eol", eol);
            ch |= s.set_field("encoding", charset);
            ch |= s.set_field("lang", lang);
            ch |= s.set_field("ro", ro);
            ch
        });
        let key = (can_undo, can_redo, modified);
        if key != self.toolbar_key {
            self.toolbar_key = key;
            ui.update(self.toolbar, |t| {
                t.set_items(chrome::toolbar_items(can_undo, can_redo, modified))
            });
        }
        let tg = self.toggles();
        ui.update(self.menu, |m| {
            let mut ch = m.set_checked("read_only", tg.read_only);
            ch |= m.set_checked("wrap", tg.wrap);
            ch |= m.set_checked("line_numbers", tg.line_numbers);
            ch |= m.set_checked("whitespace", tg.whitespace);
            ch |= m.set_checked("side_panel", tg.side_panel);
            ch |= m.set_checked("toolbar", tg.toolbar);
            for e in Eol::ALL {
                let cmd = format!("{}{}", chrome::EOL_PREFIX, e.label().to_lowercase());
                ch |= m.set_checked(&cmd, tg.eol == e);
            }
            ch
        });
    }

    pub fn refresh_recent(&mut self, ui: &mut Ui) {
        let recent = &self.state.recent;
        ui.update(self.menu, |m| rot_ui::set_recent(m, recent.iter()));
    }

    pub fn set_banner(&mut self, ui: &mut Ui, idx: usize, text: Option<String>) {
        let Some(p) = self.pages.get(idx) else { return };
        let (banner, label, reload, deleted) =
            (p.banner, p.banner_text, p.reload, p.disk == Disk::Deleted);
        match text {
            Some(t) => {
                ui.update(label, |l| l.set_text(t));
                ui.set_hidden(reload, deleted);
                ui.set_hidden(banner, false);
            }
            None => {
                ui.set_hidden(banner, true);
            }
        }
    }

    pub fn disk_changed(&mut self, ui: &mut Ui, path: &Path) {
        let Some(idx) = self
            .pages
            .iter()
            .position(|p| p.path.as_deref() == Some(path))
        else {
            return;
        };
        let now = file::stamp(path);
        let Some(p) = self.pages.get_mut(idx) else {
            return;
        };
        let name = p.name();
        match (now, p.stamp) {
            (None, _) => {
                if p.disk != Disk::Deleted {
                    p.disk = Disk::Deleted;
                    self.set_banner(ui, idx, Some(format!("{name} was deleted on disk.")));
                }
            }
            (Some(n), Some(old)) if n == old && p.disk == Disk::Clean => {}
            (Some(_), _) => {
                if !p.modified && self.cfg.editor.reload_unmodified {
                    self.reload_page(ui, idx, None);
                    self.say(ui, format!("Reloaded {name}: it changed on disk."));
                } else {
                    p.disk = Disk::Changed;
                    self.set_banner(ui, idx, Some(format!("{name} changed on disk.")));
                }
            }
        }
    }

    pub fn check_all_disks(&mut self, ui: &mut Ui) {
        let paths: Vec<PathBuf> = self.pages.iter().filter_map(|p| p.path.clone()).collect();
        for p in paths {
            self.disk_changed(ui, &p);
        }
    }

    pub fn keep_mine(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get_mut(idx) else {
            return;
        };
        if let Some(path) = &p.path {
            p.stamp = file::stamp(path);
        }
        if p.disk == Disk::Deleted {
            p.meta_dirty = true;
        }
        p.disk = Disk::Clean;
        self.set_banner(ui, idx, None);
        self.modified_changed(ui, idx);
    }

    pub fn reload_page(&mut self, ui: &mut Ui, idx: usize, forced: Option<Charset>) {
        let Some(p) = self.pages.get(idx) else { return };
        let Some(path) = p.path.clone() else {
            self.say(ui, "This document has no file to reload.");
            return;
        };
        let charset = forced.or(Some(p.charset));
        let max = u64::from(self.cfg.editor.max_file_mb);
        let l = match file::read(&path, charset, max) {
            Ok(l) => l,
            Err(e) => {
                self.problem(ui, format!("{e:#}"));
                return;
            }
        };
        let v = p.views[0];
        let text = l.text;
        ui.update(v, |t| {
            let (line, col) = t.line_col();
            let top = t.top_line();
            t.set_text(&text);
            let off = t.offset_at(line, col);
            t.select(off..off);
            t.set_top_line(top);
            t.mark_saved();
            true
        });
        if let Some(p) = self.pages.get_mut(idx) {
            p.charset = l.charset;
            p.eol = l.eol;
            p.stamp = l.stamp;
            p.disk = Disk::Clean;
            p.meta_dirty = false;
            p.modified = false;
        }
        self.set_banner(ui, idx, None);
        self.apply_highlighter(ui, idx);
        self.refresh_all(ui);
    }

    pub fn modified_changed(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get(idx) else { return };
        let dirty = p.meta_dirty;
        let m = self
            .read_view(ui, idx, rot_ui::TextArea::is_modified)
            .unwrap_or(false)
            || dirty;
        let Some(p) = self.pages.get_mut(idx) else {
            return;
        };
        if p.modified != m {
            p.modified = m;
            self.refresh_tab(ui, idx);
            self.refresh_docs(ui);
        }
        if idx == self.active {
            self.refresh_status(ui);
        }
    }

    pub fn save(&mut self, ui: &mut Ui, idx: usize, o: SaveOpts) -> Flow {
        let Some(p) = self.pages.get(idx) else {
            return Flow::Failed;
        };
        let id = p.id;
        let Some(path) = p.path.clone() else {
            self.save_as(ui, idx, false);
            return Flow::Waiting;
        };
        if p.read_only {
            let name = p.name();
            self.problem(
                ui,
                format!("{name} is read-only. Turn off Document > Read Only or use Save As."),
            );
            return Flow::Failed;
        }
        if !o.overwrite && path.exists() && p.stamp.is_some() && file::stamp(&path) != p.stamp {
            let name = p.name();
            let spec = MessageDialog::confirm(
                "Overwrite the newer file?",
                format!(
                    "{name} changed on disk after it was opened. Saving replaces those changes."
                ),
                "Overwrite",
            )
            .destructive()
            .spec();
            self.dialog(ui, spec, Pending::Overwrite(id));
            return Flow::Waiting;
        }
        let (trim, nl) = self.save_rules(idx);
        let v = p.views[0];
        ui.update(v, |t| {
            let mut c = false;
            if trim {
                c |= t.trim_trailing_whitespace();
            }
            if nl {
                c |= t.ensure_final_newline();
            }
            c
        });
        let Some(p) = self.pages.get(idx) else {
            return Flow::Failed;
        };
        let text = ui.get(v).map(rot_ui::TextArea::text).unwrap_or_default();
        let data = p.eol.apply(&text);
        let (bytes, bad) = encoding::encode(&data, p.charset);
        if bad && !o.lossy {
            let label = p.charset.label();
            let spec = MessageDialog::confirm(
                "Characters cannot be saved",
                format!("Some characters have no place in {label}. They would be replaced by numeric references."),
                "Save anyway",
            )
            .spec();
            self.dialog(ui, spec, Pending::Lossy(id));
            return Flow::Waiting;
        }
        match file::write(&path, &bytes) {
            Ok(stamp) => {
                if let Some(p) = self.pages.get_mut(idx) {
                    p.stamp = stamp;
                    p.disk = Disk::Clean;
                    p.meta_dirty = false;
                }
                ui.update(v, |t| {
                    t.mark_saved();
                    true
                });
                self.set_banner(ui, idx, None);
                self.state.recent.push(path.to_string_lossy().into_owned());
                self.refresh_recent(ui);
                self.modified_changed(ui, idx);
                self.refresh_tab(ui, idx);
                self.refresh_docs(ui);
                self.save_session(ui);
                let name = self.pages.get(idx).map(|p| p.name()).unwrap_or_default();
                self.say(ui, format!("Saved {name}."));
                Flow::Done
            }
            Err(e) => {
                self.problem(ui, format!("{e:#}. Use Save As to write it elsewhere."));
                Flow::Failed
            }
        }
    }

    fn save_rules(&self, idx: usize) -> (bool, bool) {
        let e = &self.cfg.editor;
        let r = self
            .pages
            .get(idx)
            .filter(|_| e.use_editorconfig)
            .map(|p| p.rules)
            .unwrap_or_default();
        (
            r.trim.unwrap_or(e.trim_trailing_whitespace),
            r.final_newline.unwrap_or(e.final_newline),
        )
    }

    pub fn save_as(&mut self, ui: &mut Ui, idx: usize, encoding: bool) {
        let Some(p) = self.pages.get(idx) else { return };
        let mut d = FileDialog::save(p.name());
        if let Some(dir) = p.path.as_deref().and_then(Path::parent) {
            d = d.start(dir);
        } else {
            d = d.start(self.folder.clone());
        }
        let id = p.id;
        self.file_dialog(ui, d, Pending::SaveAs { id, encoding });
    }

    pub fn save_all(&mut self, ui: &mut Ui) {
        let ids: Vec<u64> = self
            .pages
            .iter()
            .filter(|p| p.modified && p.path.is_some())
            .map(|p| p.id)
            .collect();
        for id in ids {
            if let Some(i) = self.index_of(id) {
                self.save(ui, i, SaveOpts::default());
            }
        }
    }

    pub fn request_close(&mut self, ui: &mut Ui, ids: Vec<u64>, then: After) {
        let dirty: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|id| {
                self.index_of(*id)
                    .and_then(|i| self.pages.get(i))
                    .is_some_and(|p| p.modified)
            })
            .collect();
        if dirty.is_empty() {
            self.run_after(ui, then);
            return;
        }
        let names: Vec<String> = dirty
            .iter()
            .filter_map(|id| self.index_of(*id).and_then(|i| self.pages.get(i)))
            .map(|p| p.name())
            .collect();
        self.dialog(
            ui,
            rot_ui::confirm_discard(&names),
            Pending::Unsaved { dirty, then },
        );
    }

    pub fn run_after(&mut self, ui: &mut Ui, then: After) {
        match then {
            After::Close(ids) => {
                for id in ids {
                    if let Some(i) = self.index_of(id) {
                        self.remove_page(ui, i);
                    }
                }
            }
            After::Quit => {
                self.quitting = true;
                self.save_session(ui);
                ui.quit();
            }
        }
    }

    pub fn start_chain(&mut self, ui: &mut Ui, remaining: Vec<u64>, then: After) {
        self.chain = Some(Chain { remaining, then });
        self.continue_chain(ui);
    }

    pub fn continue_chain(&mut self, ui: &mut Ui) {
        loop {
            let Some(id) = self
                .chain
                .as_ref()
                .and_then(|c| c.remaining.first().copied())
            else {
                if let Some(c) = self.chain.take() {
                    self.run_after(ui, c.then);
                }
                return;
            };
            let idx = self.index_of(id);
            let dirty = idx
                .and_then(|i| self.pages.get(i))
                .is_some_and(|p| p.modified);
            let flow = match idx {
                Some(i) if dirty => self.save(ui, i, SaveOpts::default()),
                _ => Flow::Done,
            };
            match flow {
                Flow::Done => {
                    if let Some(c) = &mut self.chain {
                        c.remaining.remove(0);
                    }
                }
                Flow::Waiting => return,
                Flow::Failed => {
                    self.chain = None;
                    return;
                }
            }
        }
    }

    pub fn chain_front(&self, id: u64) -> bool {
        self.chain
            .as_ref()
            .is_some_and(|c| c.remaining.first() == Some(&id))
    }

    pub fn chain_resume(&mut self, ui: &mut Ui, id: u64, flow: Flow) {
        if !self.chain_front(id) {
            return;
        }
        match flow {
            Flow::Done => {
                if let Some(c) = &mut self.chain {
                    c.remaining.remove(0);
                }
                self.continue_chain(ui);
            }
            Flow::Waiting => {}
            Flow::Failed => self.chain = None,
        }
    }

    pub fn remove_page(&mut self, ui: &mut Ui, idx: usize) {
        if idx >= self.pages.len() {
            return;
        }
        let p = self.pages.remove(idx);
        if let Some(path) = &p.path {
            self.state.closed.retain(|c| Path::new(c) != path);
            self.state.closed.push(path.to_string_lossy().into_owned());
            self.state.closed.truncate(session::CLOSED_MAX);
        }
        ui.remove(p.root);
        ui.update(self.tabs, |t| t.remove(idx));
        if self.pages.is_empty() {
            self.new_page(ui);
            return;
        }
        let at = if self.active > idx || self.active >= self.pages.len() {
            self.active.saturating_sub(1).min(self.pages.len() - 1)
        } else {
            self.active
        };
        self.active = at;
        self.activate_tab(ui, at);
        self.save_session(ui);
    }

    pub fn save_session(&mut self, ui: &Ui) {
        let mut docs = Vec::new();
        let mut active = 0;
        for (i, p) in self.pages.iter().enumerate() {
            let Some(path) = &p.path else { continue };
            if i == self.active {
                active = docs.len();
            }
            let (line, col, top) = ui
                .get(p.views[0])
                .map(|t| {
                    let (l, c) = t.line_col();
                    (l + 1, c + 1, t.top_line())
                })
                .unwrap_or((1, 1, 0));
            docs.push(session::Entry {
                path: path.to_string_lossy().into_owned(),
                line,
                col,
                top,
                charset: Some(p.charset.label()),
            });
        }
        self.state.docs = docs;
        self.state.active = active;
        self.state.zoom = self.zoom;
        self.state.folder = Some(self.folder.to_string_lossy().into_owned());
        let _ = session::save(&self.state);
    }

    pub fn load_folder(&mut self, ui: &mut Ui) {
        let dir = self.folder.clone();
        ui.update(self.files, |t| {
            t.update(|m| {
                let nodes = files::list(&dir, m.cells_mut());
                m.set_roots(&nodes);
            })
        });
    }

    pub fn expand_folder(&mut self, ui: &mut Ui, key: u64) {
        ui.update(self.files, |t| {
            t.update(|m| {
                let Some(dir) = m.cells().path(key).map(Path::to_path_buf) else {
                    return;
                };
                let nodes = files::list(&dir, m.cells_mut());
                m.set_children(key, &nodes);
            })
        });
    }

    pub fn path_of_key(&self, ui: &Ui, key: u64) -> Option<PathBuf> {
        ui.get(self.files)
            .and_then(|t| t.model().cells().path(key).map(Path::to_path_buf))
    }

    pub fn reload_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<crate::config::Config>(texts);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        let (o, n) = (&old.editor, &self.cfg.editor);
        if o.wrap != n.wrap {
            self.view.wrap = n.wrap;
            self.view.wrap_touched = true;
        }
        if o.line_numbers != n.line_numbers {
            self.view.line_numbers = n.line_numbers;
        }
        if o.show_whitespace != n.show_whitespace {
            self.view.whitespace = n.show_whitespace;
        }
        if o.side_panel != n.side_panel {
            self.view.side = n.side_panel;
            let collapsed = !self.view.side;
            ui.update(self.side, |s| s.set_collapsed(collapsed));
        }
        match rot_ui::standard::problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
        for i in 0..self.pages.len() {
            self.apply_options(ui, i);
            self.apply_highlighter(ui, i);
        }
        self.refresh_status(ui);
    }
}
