use crate::cmd::Command;
use rot_ui::standard::Configured;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rot_ui::StatusReport;
use rot_ui::{
    Case, ClipData, Event, FileDialog, FindOpts, Mark, Matcher, ProgressState, QUICK_KEY,
    QuickItem, QuickPick, RecentChoice, SortOpts, TextArea, Ui, WidgetId,
};

use crate::app::{After, Editor, OpenReq, Pending, Target};
use crate::dialogs;
use crate::docs::SaveOpts;
use crate::encoding::{self, Charset};
use crate::file::Eol;
use crate::page::Split;
use crate::search::{self, Query};
use crate::syntax::{self, PLAIN};
use crate::words;

const QUICK_OPEN_LIMIT: usize = 50_000;

const MAX_MARKS: usize = 20_000;

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn matches_in(text: &str, range: &Range<usize>, m: &Matcher, cap: usize) -> Vec<Range<usize>> {
    let hay = text.get(range.clone()).unwrap_or("");
    m.find_iter(hay)
        .take(cap)
        .map(|r| r.start + range.start..r.end + range.start)
        .collect()
}

impl Editor {
    pub fn handle(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::Visible(true) => self.check_all_disks(ui),
            Event::WindowState { fullscreen, .. } => self.view.fullscreen = fullscreen,
            Event::Cancel => self.escape(ui),
            Event::SelectionChanged(w, i) => {
                if w == self.tabs {
                    self.activate_tab(ui, i);
                } else if let Some(idx) = self.pages.iter().position(|p| p.owns(w)) {
                    self.caret_moved(ui, idx);
                }
            }
            Event::Changed(w) => {
                if let Some(idx) = self.pages.iter().position(|p| p.owns(w)) {
                    self.text_changed(ui, idx);
                } else if let Some(idx) = self.pages.iter().position(|p| w == p.find) {
                    self.find_changed(ui, idx);
                }
            }
            Event::TabCloseRequested(w, i) if w == self.tabs => {
                if let Some(p) = self.pages.get(i) {
                    let id = p.id;
                    self.request_close(ui, vec![id], After::Close(vec![id]));
                }
            }
            Event::Clicked(w) => self.clicked(ui, w),
            Event::Activated(w, row) if w == self.docs => self.activate_tab(ui, row),
            Event::RowActivated(w, key) => {
                if w == self.files {
                    if let Some(p) = self.path_of_key(ui, key).filter(|p| p.is_file()) {
                        self.open(
                            ui,
                            OpenReq::new(Target {
                                path: p,
                                ..Target::default()
                            }),
                        );
                    }
                } else if w == self.results {
                    self.open_hit(ui, key);
                }
            }
            Event::TreeExpandRequested(w, key) if w == self.files => self.expand_folder(ui, key),
            Event::Dropped(_, data, _) => {
                let paths = data
                    .produce("text/uri-list")
                    .map(|b| rot_ui::uri_list_paths(&b))
                    .unwrap_or_default();
                for p in paths {
                    self.open(
                        ui,
                        OpenReq::new(Target {
                            path: p,
                            ..Target::default()
                        }),
                    );
                }
            }
            _ => {}
        }
    }

    fn clicked(&mut self, ui: &mut Ui, w: WidgetId) {
        if w == self.status {
            self.cancel_search(ui);
            return;
        }
        let hit = self
            .pages
            .iter()
            .position(|p| w == p.reload || w == p.keep)
            .and_then(|i| self.pages.get(i).map(|p| (i, w == p.reload)));
        match hit {
            Some((i, true)) => self.reload_page(ui, i, None),
            Some((i, false)) => self.keep_mine(ui, i),
            None => {}
        }
    }

    fn escape(&mut self, ui: &mut Ui) {
        if self.results_open {
            self.results_open = false;
            ui.set_hidden(self.results, true);
            return;
        }
        if self.page().is_some_and(|p| p.find_shown) {
            self.close_find(ui);
        }
    }

    pub fn quit(&mut self, ui: &mut Ui) {
        for i in 0..self.pages.len() {
            self.cache_position(ui, i);
        }
        let ids: Vec<u64> = self.pages.iter().map(|p| p.id).collect();
        self.request_close(ui, ids, After::Quit);
    }

    fn cache_position(&mut self, ui: &Ui, _idx: usize) {
        self.save_session(ui);
    }

    pub fn caret_moved(&mut self, ui: &mut Ui, idx: usize) {
        if idx != self.active {
            return;
        }
        self.refresh_status(ui);
        if self.page().is_some_and(|p| p.find_shown) {
            self.refresh_matches(ui, idx);
        } else {
            self.apply_marks(ui, idx);
        }
    }

    pub fn text_changed(&mut self, ui: &mut Ui, idx: usize) {
        self.modified_changed(ui, idx);
        if idx == self.active {
            self.refresh_status(ui);
            if self.page().is_some_and(|p| p.find_shown) {
                self.refresh_matches(ui, idx);
            } else {
                self.apply_marks(ui, idx);
            }
        }
    }

    fn edit(&mut self, ui: &mut Ui, f: impl FnOnce(&mut TextArea) -> bool) {
        let idx = self.active;
        if self.with_view(ui, f).unwrap_or(false) {
            self.text_changed(ui, idx);
        }
    }

    pub fn command(&mut self, ui: &mut Ui, c: &str) {
        match rot_ui::recent_choice(c) {
            Some(RecentChoice::Open(i)) => {
                if let Some(p) = self.state.recent.get(i).map(PathBuf::from) {
                    let mut req = OpenReq::new(Target {
                        path: p,
                        ..Target::default()
                    });
                    req.create = false;
                    self.open(ui, req);
                }
                return;
            }
            Some(RecentChoice::Clear) => {
                self.state.recent.clear();
                self.refresh_recent(ui);
                return;
            }
            None => {}
        }
        if let Some(e) = c.strip_prefix(crate::chrome::EOL_PREFIX) {
            if let Some(e) = Eol::parse(e) {
                self.set_eol(ui, e);
            }
            return;
        }
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    pub fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::New => {
                self.new_page(ui);
            }
            Command::Open => {
                let start = self
                    .page()
                    .and_then(|p| p.path.as_deref())
                    .and_then(std::path::Path::parent)
                    .map_or_else(|| self.folder.clone(), PathBuf::from);
                self.file_dialog(
                    ui,
                    FileDialog::open().multiple(true).start(start),
                    Pending::Open,
                );
            }
            Command::OpenFolder => {
                let d = FileDialog::folder().start(self.folder.clone());
                self.file_dialog(ui, d, Pending::OpenFolder);
            }
            Command::Save => {
                let i = self.active;
                self.save(ui, i, SaveOpts::default());
            }
            Command::SaveAs => {
                let i = self.active;
                self.save_as(ui, i, false);
            }
            Command::SaveAll => self.save_all(ui),
            Command::Reload | Command::Refresh => self.reload_active(ui, None),
            Command::ReopenClosed => self.reopen_closed(ui),
            Command::Close => {
                if let Some(p) = self.page() {
                    let id = p.id;
                    self.request_close(ui, vec![id], After::Close(vec![id]));
                }
            }
            Command::CloseOthers => {
                let keep = self.page().map(|p| p.id);
                let ids: Vec<u64> = self
                    .pages
                    .iter()
                    .map(|p| p.id)
                    .filter(|i| Some(*i) != keep)
                    .collect();
                self.request_close(ui, ids.clone(), After::Close(ids));
            }
            Command::CloseAll => {
                let ids: Vec<u64> = self.pages.iter().map(|p| p.id).collect();
                self.request_close(ui, ids.clone(), After::Close(ids));
            }
            Command::Quit => self.quit(ui),
            Command::NextTab | Command::PreviousTab => {
                let n = self.pages.len();
                if n > 1 {
                    let i = if cmd == Command::NextTab {
                        (self.active + 1) % n
                    } else {
                        (self.active + n - 1) % n
                    };
                    self.activate_tab(ui, i);
                }
            }
            Command::Undo => self.edit(ui, TextArea::undo),
            Command::Redo => self.edit(ui, TextArea::redo),
            Command::Cut => self.cut(ui),
            Command::Copy => self.copy(ui),
            Command::Paste => {
                if let Some(v) = self.view_id(ui, self.active) {
                    ui.paste_as(v, &rot_ui::TEXT_MIMES);
                }
            }
            Command::SelectAll => {
                self.with_view(ui, |t| {
                    let n = t.len();
                    t.select(0..n)
                });
            }
            Command::DuplicateLine => self.edit(ui, TextArea::duplicate_lines),
            Command::DeleteLine => self.edit(ui, TextArea::delete_lines),
            Command::MoveLineUp => self.edit(ui, |t| t.move_lines(false)),
            Command::MoveLineDown => self.edit(ui, |t| t.move_lines(true)),
            Command::JoinLines => self.edit(ui, TextArea::join_lines),
            Command::SelectLine => {
                self.with_view(ui, TextArea::select_line);
            }
            Command::AddNextMatch => {
                self.with_view(ui, TextArea::add_next_match);
            }
            Command::SelectAllMatches => {
                self.with_view(ui, TextArea::select_all_matches);
            }
            Command::AddCaretAbove => {
                self.with_view(ui, |t| t.add_caret_vertical(false));
            }
            Command::AddCaretBelow => {
                self.with_view(ui, |t| t.add_caret_vertical(true));
            }
            Command::InsertLineBelow => self.edit(ui, |t| t.insert_line(false)),
            Command::InsertLineAbove => self.edit(ui, |t| t.insert_line(true)),
            Command::Indent => self.edit(ui, TextArea::indent),
            Command::Outdent => self.edit(ui, TextArea::outdent),
            Command::ToggleComment => self.toggle_comment(ui, false),
            Command::ToggleBlockComment => self.toggle_comment(ui, true),
            Command::Uppercase => self.edit(ui, |t| t.change_case(Case::Upper)),
            Command::Lowercase => self.edit(ui, |t| t.change_case(Case::Lower)),
            Command::Capitalize => self.edit(ui, |t| t.change_case(Case::Title)),
            Command::SortLines => self.edit(ui, |t| t.sort_lines(SortOpts::default())),
            Command::SortLinesDesc => self.edit(ui, |t| {
                t.sort_lines(SortOpts {
                    reverse: true,
                    ..SortOpts::default()
                })
            }),
            Command::SortLinesUnique => self.edit(ui, |t| {
                t.sort_lines(SortOpts {
                    unique: true,
                    ..SortOpts::default()
                })
            }),
            Command::TrimWhitespace => self.edit(ui, TextArea::trim_trailing_whitespace),
            Command::IndentToSpaces => self.edit(ui, |t| t.convert_indent(true)),
            Command::IndentToTabs => self.edit(ui, |t| t.convert_indent(false)),
            Command::Complete => self.complete(ui),
            Command::GotoLine => {
                let (line, lines) = self
                    .read_view(ui, self.active, |t| (t.line_col().0 + 1, t.line_count()))
                    .unwrap_or((1, 1));
                self.dialog(ui, dialogs::goto(line, lines), Pending::Goto);
            }
            Command::Print => self.print_dialog(ui),
            Command::GotoSymbol => self.goto_symbol(ui),
            Command::QuickOpen => self.quick_open(ui),
            Command::Palette => self.palette(ui),
            Command::Find => self.show_find(ui, false),
            Command::FindNext => self.find_step(ui, true),
            Command::FindPrevious => self.find_step(ui, false),
            Command::FindClose => self.close_find(ui),
            Command::Replace => self.show_find(ui, true),
            Command::ReplaceOne => self.replace_one(ui),
            Command::ReplaceAll => self.replace_all(ui),
            Command::FindInFiles => self.find_in_files_dialog(ui),
            Command::ZoomIn => self.set_zoom(ui, self.zoom.saturating_add(1)),
            Command::ZoomOut => self.set_zoom(ui, self.zoom.saturating_sub(1)),
            Command::ZoomReset => self.set_zoom(ui, 0),
            Command::SidePanel => {
                self.view.side = !self.view.side;
                let collapsed = !self.view.side;
                ui.update(self.side, |s| s.set_collapsed(collapsed));
                self.refresh_status(ui);
            }
            Command::Toolbar => {
                let (toolbar, menu) = (self.toolbar, self.menu);
                self.tview.toggle(ui, toolbar, menu);
            }
            Command::Wrap => {
                self.view.wrap = !self.view.wrap;
                self.view.wrap_touched = true;
                self.reapply_options(ui);
            }
            Command::LineNumbers => {
                self.view.line_numbers = !self.view.line_numbers;
                self.reapply_options(ui);
            }
            Command::Whitespace => {
                self.view.whitespace = !self.view.whitespace;
                self.reapply_options(ui);
            }
            Command::Split => {
                let next = if self.page().is_some_and(|p| p.split == Split::None) {
                    Split::Right
                } else {
                    Split::None
                };
                self.set_split(ui, next);
            }
            Command::SplitRight => self.set_split(ui, Split::Right),
            Command::SplitDown => self.set_split(ui, Split::Down),
            Command::Unsplit => self.set_split(ui, Split::None),
            Command::Fullscreen => {
                self.view.fullscreen = !self.view.fullscreen;
                ui.set_fullscreen(self.view.fullscreen);
            }
            Command::Language => self.language_dialog(ui),
            Command::ReopenEncoding => {
                let sel = self.page().and_then(|p| {
                    encoding::LABELS
                        .iter()
                        .position(|l| *l == p.charset.label())
                });
                let items = encoding::LABELS.iter().map(ToString::to_string).collect();
                self.dialog(
                    ui,
                    dialogs::choice("Reopen with encoding", "Encoding", items, sel),
                    Pending::Reopen,
                );
            }
            Command::SaveEncoding => {
                let sel = self.page().and_then(|p| {
                    encoding::LABELS
                        .iter()
                        .position(|l| *l == p.charset.label())
                });
                let items = encoding::LABELS.iter().map(ToString::to_string).collect();
                self.dialog(
                    ui,
                    dialogs::choice("Save with encoding", "Encoding", items, sel),
                    Pending::SaveEncoding,
                );
            }
            Command::Indentation => {
                let (spaces, width) = self
                    .read_view(ui, self.active, |t| {
                        (t.options().insert_spaces, t.options().tab_width)
                    })
                    .unwrap_or((true, 4));
                self.dialog(
                    ui,
                    dialogs::indentation(spaces, width),
                    Pending::Indentation,
                );
            }
            Command::ReadOnly => {
                if let Some(p) = self.pages.get_mut(self.active) {
                    p.read_only = !p.read_only;
                }
                let i = self.active;
                self.apply_options(ui, i);
                self.refresh_status(ui);
            }
        }
    }

    fn reapply_options(&mut self, ui: &mut Ui) {
        for i in 0..self.pages.len() {
            self.apply_options(ui, i);
        }
        self.refresh_status(ui);
    }

    fn set_zoom(&mut self, ui: &mut Ui, z: i8) {
        self.zoom = z.clamp(-8, 24);
        let z = self.zoom;
        let views: Vec<_> = self.pages.iter().flat_map(|p| p.views).collect();
        for v in views {
            ui.update(v, |t| {
                t.zoom(z);
                false
            });
        }
    }

    fn set_split(&mut self, ui: &mut Ui, mode: Split) {
        let Some(p) = self.pages.get_mut(self.active) else {
            return;
        };
        p.split = mode;
        let (editors, [v0, v1]) = (p.editors, p.views);
        let state = ui.get(v0).map(|t| (t.selection(), t.top_line()));
        match mode {
            Split::None => {
                ui.set_hidden(v1, true);
                ui.set_focus(Some(v0.id()));
            }
            Split::Right | Split::Down => {
                let lay = if mode == Split::Right {
                    rot_ui::Layout::row()
                } else {
                    rot_ui::Layout::column()
                };
                ui.set_layout(editors, lay.align(rot_ui::Align::Stretch).grow(1.0));
                ui.set_hidden(v1, false);
                if let Some((sel, top)) = state {
                    ui.update(v1, |t| {
                        t.select(sel);
                        t.set_top_line(top);
                        true
                    });
                }
            }
        }
        let i = self.active;
        self.apply_options(ui, i);
        self.apply_marks(ui, i);
    }

    fn copy(&mut self, ui: &mut Ui) {
        let text = self
            .read_view(ui, self.active, TextArea::copy_text)
            .unwrap_or_default();
        if !text.is_empty() {
            ui.set_clipboard(ClipData::text(text));
        }
    }

    fn cut(&mut self, ui: &mut Ui) {
        let mut text = None;
        self.edit(ui, |t| {
            text = t.cut();
            text.is_some()
        });
        if let Some(text) = text {
            ui.set_clipboard(ClipData::text(text));
        }
    }

    fn comment_tokens(&self) -> (Option<String>, Option<(String, String)>) {
        let name = self
            .page()
            .and_then(|p| p.syntax.as_ref())
            .map_or(PLAIN, |s| s.name.as_str());
        let base = syntax::comment_tokens(name);
        let line = self
            .cfg
            .language(name)
            .and_then(|l| l.comment().map(str::to_string))
            .or_else(|| base.line.map(str::to_string));
        (
            line,
            base.block.map(|(a, b)| (a.to_string(), b.to_string())),
        )
    }

    fn toggle_comment(&mut self, ui: &mut Ui, block: bool) {
        let (line, blk) = self.comment_tokens();
        match (block, line, blk) {
            (false, Some(l), _) | (true, Some(l), None) => {
                self.edit(ui, |t| t.toggle_comment(&l));
            }
            (_, _, Some((a, b))) => {
                self.edit(ui, |t| t.toggle_block_comment(&a, &b));
            }
            _ => self.say(ui, "This language has no comment syntax."),
        }
    }

    fn complete(&mut self, ui: &mut Ui) {
        let Some(vid) = self.view_id(ui, self.active) else {
            return;
        };
        let mut set: HashSet<String> = HashSet::new();
        for (i, p) in self.pages.iter().enumerate() {
            let Some(t) = ui.get(p.views[0]) else {
                continue;
            };
            let around = if i == self.active { t.caret() } else { 0 };
            words::collect(&t.rope(), around, &mut set);
        }
        let items: Vec<String> = set.into_iter().collect();
        let spec = ui.get_mut(vid).and_then(|t| t.complete(items));
        match spec {
            Some(s) => ui.open_popup(vid, s),
            None => self.say(ui, "No completions."),
        }
    }

    fn set_eol(&mut self, ui: &mut Ui, eol: Eol) {
        if let Some(p) = self.pages.get_mut(self.active)
            && p.eol != eol
        {
            p.eol = eol;
            p.meta_dirty = true;
        }
        let i = self.active;
        self.modified_changed(ui, i);
        self.refresh_status(ui);
    }

    fn reload_active(&mut self, ui: &mut Ui, forced: Option<Charset>) {
        let Some(p) = self.page() else { return };
        if p.path.is_none() {
            self.say(ui, "This document has no file to reload.");
            return;
        }
        if p.modified {
            let id = p.id;
            let spec = rot_ui::MessageDialog::confirm(
                "Discard changes?",
                "Reloading replaces the text with the file on disk.",
                "Reload",
            )
            .destructive()
            .spec();
            self.dialog(ui, spec, Pending::DiscardReload { id, forced });
        } else {
            let i = self.active;
            self.reload_page(ui, i, forced);
        }
    }

    fn reopen_closed(&mut self, ui: &mut Ui) {
        while let Some(p) = self.state.closed.pop() {
            let path = PathBuf::from(p);
            if path.exists() {
                self.open(
                    ui,
                    OpenReq::new(Target {
                        path,
                        ..Target::default()
                    }),
                );
                return;
            }
        }
        self.say(ui, "No closed tab to reopen.");
    }

    fn language_dialog(&mut self, ui: &mut Ui) {
        let mut items = vec![PLAIN.to_string()];
        items.extend(self.sets.names());
        let cur = self
            .page()
            .and_then(|p| p.syntax.as_ref())
            .map_or(PLAIN, |s| s.name.as_str());
        let sel = items.iter().position(|n| n == cur);
        self.dialog(
            ui,
            dialogs::choice("Language", "Syntax highlighting", items, sel),
            Pending::Language,
        );
    }

    fn goto_symbol(&mut self, ui: &mut Ui) {
        let Some(text) = self.read_view(ui, self.active, |t| t.text()) else {
            return;
        };
        let symbols = self
            .page()
            .and_then(|p| p.syntax.as_ref())
            .map(|syn| self.sets.symbols(syn, &text))
            .unwrap_or_default();
        if symbols.is_empty() {
            self.say(ui, "This document has no symbols the language defines.");
            return;
        }
        let cursor = self
            .read_view(ui, self.active, |t| t.line_col().0 + 1)
            .unwrap_or(1);
        let selected = symbols.iter().rposition(|s| s.line <= cursor);
        let items = symbols
            .iter()
            .map(|s| {
                QuickItem::new(s.name.as_str()).detail(format!(
                    "{} \u{b7} line {}",
                    s.kind.label(),
                    s.line
                ))
            })
            .collect();
        let lines = symbols.iter().map(|s| s.line).collect();
        let pick = QuickPick::new("Go to symbol", items)
            .placeholder("Symbol name")
            .selected(selected);
        self.dialog(ui, pick.spec(), Pending::Symbol(lines));
    }

    fn print_dialog(&mut self, ui: &mut Ui) {
        let Some(p) = self.page() else { return };
        let Some(path) = p.path.clone() else {
            self.problem(ui, "Save the document before printing it.");
            return;
        };
        if p.modified {
            self.problem(ui, "Save the document before printing it.");
            return;
        }
        if !rot_desktop::printers::can_submit() {
            self.problem(
                ui,
                "No print system found: install CUPS so that lp is available.",
            );
            return;
        }
        self.dialog(ui, rot_ui::print_dialog(true), Pending::Print(path));
    }

    fn quick_open(&mut self, ui: &mut Ui) {
        let mut files: Vec<PathBuf> = ignore::WalkBuilder::new(&self.folder)
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
            .take(QUICK_OPEN_LIMIT)
            .map(ignore::DirEntry::into_path)
            .collect();
        files.sort();
        if files.is_empty() {
            self.say(ui, "The folder has no files to open.");
            return;
        }
        let items = files
            .iter()
            .map(|p| {
                let rel = p.strip_prefix(&self.folder).unwrap_or(p);
                QuickItem::new(rel.to_string_lossy())
            })
            .collect();
        let pick = QuickPick::new("Open file", items)
            .placeholder("File name")
            .action("Open");
        self.dialog(ui, pick.spec(), Pending::QuickOpen(files));
    }

    fn palette(&mut self, ui: &mut Ui) {
        let (names, items): (Vec<String>, Vec<QuickItem>) = self
            .component
            .schema()
            .commands()
            .iter()
            .filter(|c| !c.label.is_empty() && c.name != "palette")
            .map(|c| {
                (
                    c.name.clone(),
                    QuickItem::new(c.label.as_str()).detail(c.chord.replace('|', ", ")),
                )
            })
            .unzip();
        let pick = QuickPick::new("Command palette", items)
            .placeholder("Command")
            .action("Run");
        self.dialog(ui, pick.spec(), Pending::Palette(names));
    }

    fn set_language(&mut self, ui: &mut Ui, name: &str) {
        let s = self.sets.by_name(name);
        let i = self.active;
        if let Some(p) = self.pages.get_mut(i) {
            p.syntax = s;
        }
        self.apply_options(ui, i);
        self.apply_highlighter(ui, i);
        self.refresh_status(ui);
    }

    pub fn show_find(&mut self, ui: &mut Ui, replace: bool) {
        let i = self.active;
        let sel = self
            .read_view(ui, i, |t| {
                let s = t.selected_text();
                (!s.is_empty() && !s.contains('\n')).then_some((s, t.selection()))
            })
            .flatten();
        let scope = self
            .read_view(ui, i, TextArea::selection)
            .filter(|r| !r.is_empty());
        let Some(p) = self.pages.get_mut(i) else {
            return;
        };
        p.find_shown = true;
        let (find, in_sel) = (
            p.find,
            ui.get(p.find).is_some_and(|b| b.opts().in_selection),
        );
        if in_sel {
            p.scope = scope;
        }
        ui.set_hidden(find, false);
        ui.update(find, |b| {
            let mut c = b.set_replace(replace);
            match &sel {
                Some((s, _)) => c |= b.set_query(s.clone()),
                None => b.focus_query(),
            }
            c
        });
        ui.set_focus(Some(find.id()));
        self.refresh_matches(ui, i);
    }

    pub fn close_find(&mut self, ui: &mut Ui) {
        let i = self.active;
        let Some(p) = self.pages.get_mut(i) else {
            return;
        };
        p.find_shown = false;
        p.matches.clear();
        let (find, v0) = (p.find, p.views[0]);
        ui.set_hidden(find, true);
        ui.set_focus(Some(v0.id()));
        self.apply_marks(ui, i);
    }

    fn find_changed(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get_mut(idx) else {
            return;
        };
        let in_sel = ui.get(p.find).is_some_and(|b| b.opts().in_selection);
        if !in_sel {
            p.scope = None;
        } else if p.scope.is_none() {
            let v = p.views[0];
            p.scope = ui.get(v).map(TextArea::selection).filter(|r| !r.is_empty());
        }
        self.refresh_matches(ui, idx);
        if idx == self.active {
            self.find_step_from_query(ui);
        }
    }

    fn find_step_from_query(&mut self, ui: &mut Ui) {
        let i = self.active;
        let Some(sel_start) = self.read_view(ui, i, |t| t.selection().start) else {
            return;
        };
        let Some(m) = self.matcher(ui, i) else { return };
        let Ok(m) = m else { return };
        let (text, range) = self.scoped_text(ui, i);
        let hit = matches_in(&text, &range, &m, usize::MAX)
            .into_iter()
            .find(|r| r.start >= sel_start);
        if let Some(r) = hit {
            self.select_match(ui, i, r);
        }
    }

    fn matcher(&self, ui: &Ui, idx: usize) -> Option<Result<Matcher, String>> {
        let p = self.pages.get(idx)?;
        let bar = ui.get(p.find)?;
        (!bar.query().is_empty()).then(|| Matcher::new(bar.query(), bar.opts()))
    }

    fn scoped_text(&self, ui: &Ui, idx: usize) -> (String, Range<usize>) {
        let Some(p) = self.pages.get(idx) else {
            return (String::new(), 0..0);
        };
        let text = ui.get(p.views[0]).map(TextArea::text).unwrap_or_default();
        let scope = ui
            .get(p.find)
            .is_some_and(|b| b.opts().in_selection)
            .then(|| p.scope.clone())
            .flatten()
            .filter(|r| r.end <= text.len());
        let range = scope.unwrap_or(0..text.len());
        (text, range)
    }

    pub fn refresh_matches(&mut self, ui: &mut Ui, idx: usize) {
        let limit = usize::try_from(self.cfg.editor.highlight_max_kb).unwrap_or(0) << 10;
        let Some(p) = self.pages.get(idx) else { return };
        let (find, shown) = (p.find, p.find_shown);
        if !shown {
            self.set_matches(ui, idx, Vec::new());
            return;
        }
        let m = self.matcher(ui, idx);
        let len = ui.get(p.views[0]).map_or(0, TextArea::len);
        let sel = self.read_view(ui, idx, TextArea::selection).unwrap_or(0..0);
        let (matches, count, error) = match m {
            None => (Vec::new(), None, None),
            Some(Err(e)) => (Vec::new(), None, Some(e)),
            Some(Ok(m)) if len <= limit => {
                let (text, range) = self.scoped_text(ui, idx);
                let ms = matches_in(&text, &range, &m, MAX_MARKS);
                let cur = ms
                    .iter()
                    .position(|r| *r == sel)
                    .or_else(|| ms.iter().position(|r| r.start >= sel.end));
                let count = Some(match (ms.len(), cur) {
                    (0, _) => (0, 0),
                    (n, Some(c)) => (c + 1, n),
                    (n, None) => (1, n),
                });
                (ms, count, None)
            }
            Some(Ok(_)) => (Vec::new(), None, None),
        };
        ui.update(find, |b| {
            let a = b.set_error(error);
            let c = b.set_count(count);
            a | c
        });
        self.set_matches(ui, idx, matches);
    }

    fn set_matches(&mut self, ui: &mut Ui, idx: usize, ms: Vec<Range<usize>>) {
        if let Some(p) = self.pages.get_mut(idx) {
            p.matches = ms;
        }
        self.apply_marks(ui, idx);
    }

    pub fn apply_marks(&mut self, ui: &mut Ui, idx: usize) {
        let Some(p) = self.pages.get(idx) else { return };
        let sel = self.read_view(ui, idx, TextArea::selection).unwrap_or(0..0);
        let mut marks: Vec<(Range<usize>, Mark)> = p
            .matches
            .iter()
            .map(|r| {
                let k = if *r == sel {
                    Mark::CurrentMatch
                } else {
                    Mark::Match
                };
                (r.clone(), k)
            })
            .collect();
        if let Some((a, b)) = self
            .read_view(ui, idx, TextArea::matching_bracket)
            .flatten()
        {
            marks.push((a..a + 1, Mark::Bracket));
            marks.push((b..b + 1, Mark::Bracket));
        }
        for v in p.views {
            let m = marks.clone();
            ui.update(v, |t| t.set_marks(m));
        }
    }

    fn select_match(&mut self, ui: &mut Ui, idx: usize, r: Range<usize>) {
        let Some(v) = self.view_id(ui, idx) else {
            return;
        };
        let start = r.start;
        ui.update(v, |t| {
            t.select(r);
            t.scroll_to(start, true);
            true
        });
        self.caret_moved(ui, idx);
    }

    pub fn find_step(&mut self, ui: &mut Ui, forward: bool) {
        let i = self.active;
        if !self.page().is_some_and(|p| p.find_shown) {
            self.show_find(ui, false);
            return;
        }
        let m = match self.matcher(ui, i) {
            Some(Ok(m)) => m,
            Some(Err(e)) => {
                self.problem(ui, e);
                return;
            }
            None => {
                self.show_find(ui, false);
                return;
            }
        };
        let sel = self.read_view(ui, i, TextArea::selection).unwrap_or(0..0);
        let (text, range) = self.scoped_text(ui, i);
        let found = if forward {
            let mut it = matches_in(&text, &range, &m, usize::MAX)
                .into_iter()
                .peekable();
            let first = it.peek().cloned();
            it.find(|r| r.start >= sel.end)
                .map(|r| (r, false))
                .or(first.map(|r| (r, true)))
        } else {
            let all = matches_in(&text, &range, &m, usize::MAX);
            all.iter()
                .rev()
                .find(|r| r.start < sel.start)
                .cloned()
                .map(|r| (r, false))
                .or(all.last().cloned().map(|r| (r, true)))
        };
        match found {
            Some((r, wrapped)) => {
                self.select_match(ui, i, r);
                if wrapped {
                    self.say(ui, "Search wrapped around.");
                }
            }
            None => {
                if let Some(p) = self.pages.get(i) {
                    ui.update(p.find, |b| b.set_count(Some((0, 0))));
                }
                self.say(ui, "No matches.");
            }
        }
    }

    fn replacement(&self, ui: &Ui, idx: usize) -> Option<(String, bool)> {
        let p = self.pages.get(idx)?;
        let b = ui.get(p.find)?;
        let regex = b.opts().regex;
        let r = b.replacement();
        Some((if regex { unescape(r) } else { r.to_string() }, regex))
    }

    fn replace_one(&mut self, ui: &mut Ui) {
        let i = self.active;
        let Some(Ok(m)) = self.matcher(ui, i) else {
            self.find_step(ui, true);
            return;
        };
        let Some((rep, _)) = self.replacement(ui, i) else {
            return;
        };
        let sel = self.read_view(ui, i, TextArea::selection).unwrap_or(0..0);
        let (text, range) = self.scoped_text(ui, i);
        let hay = text.get(range.clone()).unwrap_or("");
        let local = (
            sel.start.checked_sub(range.start),
            sel.end.checked_sub(range.start),
        );
        let exact = match local {
            (Some(a), Some(b)) if !sel.is_empty() && sel.start >= range.start => m
                .find_iter(hay)
                .take_while(|r| r.start <= a)
                .find(|r| r.start == a && r.end == b),
            _ => None,
        };
        if let Some(r) = exact {
            let out = m.expand(hay, r, &rep);
            self.edit(ui, |t| {
                t.edit(sel, &out);
                true
            });
        }
        self.find_step(ui, true);
    }

    fn replace_all(&mut self, ui: &mut Ui) {
        let i = self.active;
        let Some(Ok(m)) = self.matcher(ui, i) else {
            self.find_step(ui, true);
            return;
        };
        let Some((rep, _)) = self.replacement(ui, i) else {
            return;
        };
        if self
            .read_view(ui, i, |t| t.options().read_only)
            .unwrap_or(true)
        {
            self.say(ui, "This document is read-only.");
            return;
        }
        let (text, range) = self.scoped_text(ui, i);
        let hay = text.get(range.clone()).unwrap_or("");
        let ms: Vec<Range<usize>> = m.find_iter(hay).collect();
        let (Some(first), Some(last)) = (ms.first().cloned(), ms.last().cloned()) else {
            self.say(ui, "No matches.");
            return;
        };
        let mut out = String::new();
        let mut at = first.start;
        for r in &ms {
            out.push_str(hay.get(at..r.start).unwrap_or(""));
            out.push_str(&m.expand(hay, r.clone(), &rep));
            at = r.end;
        }
        let span = first.start + range.start..last.end + range.start;
        let n = ms.len();
        self.edit(ui, |t| {
            t.edit(span, &out);
            true
        });
        self.say(
            ui,
            format!("Replaced {}.", rot_core::fmt::count(n, "match", "matches")),
        );
    }

    fn find_in_files_dialog(&mut self, ui: &mut Ui) {
        let i = self.active;
        let sel = self
            .read_view(ui, i, TextArea::selected_text)
            .filter(|s| !s.is_empty() && !s.contains('\n'));
        let (query, opts) = match (&sel, self.page().and_then(|p| ui.get(p.find))) {
            (Some(s), Some(b)) => (s.clone(), b.opts()),
            (Some(s), None) => (s.clone(), FindOpts::default()),
            (None, Some(b)) => (
                if b.query().is_empty() {
                    self.last_query.clone()
                } else {
                    b.query().to_string()
                },
                b.opts(),
            ),
            (None, None) => (self.last_query.clone(), FindOpts::default()),
        };
        let folder = self.folder.to_string_lossy().into_owned();
        self.dialog(
            ui,
            dialogs::find_in_files(&query, &folder, &self.last_globs, opts),
            Pending::FindInFiles,
        );
    }

    fn start_search(&mut self, ui: &mut Ui, q: Query) {
        self.cancel_search(ui);
        let Some(w) = self.waker.clone() else { return };
        self.search_run += 1;
        let run = self.search_run;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Some(Arc::clone(&cancel));
        let root = q.root.clone();
        ui.update(self.results, |t| {
            t.update(|m| {
                m.rows.clear();
                m.root = root;
            });
            true
        });
        self.results_open = true;
        ui.set_hidden(self.results, false);
        ui.update(self.status, |s| {
            s.set_progress(Some(
                ProgressState::new("Searching\u{2026}", None).cancellable(true),
            ))
        });
        if let Err(e) = search::spawn(&w, run, q, cancel) {
            self.problem(ui, format!("Cannot start the search: {e}"));
        }
    }

    fn cancel_search(&mut self, ui: &mut Ui) {
        if let Some(c) = self.search_cancel.take() {
            c.store(true, Ordering::Relaxed);
            ui.update(self.status, |s| s.set_progress(None));
        }
    }

    pub fn search_batch(&mut self, ui: &mut Ui, b: search::Batch) {
        if b.run != self.search_run {
            return;
        }
        let hits = b.hits;
        ui.update(self.results, |t| {
            t.update(|m| m.rows.extend(hits));
            true
        });
    }

    pub fn search_done(&mut self, ui: &mut Ui, d: search::Done) {
        if d.run != self.search_run {
            return;
        }
        self.search_cancel = None;
        ui.update(self.status, |s| s.set_progress(None));
        match d.error {
            Some(e) => {
                self.results_open = false;
                ui.set_hidden(self.results, true);
                self.problem(ui, e);
            }
            None => {
                let n = ui
                    .get(self.results)
                    .map_or(0, |t| rot_ui::TableModel::len(t.model()));
                let more = if d.truncated {
                    " (stopped at the limit)"
                } else {
                    ""
                };
                self.say(
                    ui,
                    format!(
                        "{} in {}{more}.",
                        rot_core::fmt::count(n, "match", "matches"),
                        rot_core::fmt::count(d.files, "file", "files")
                    ),
                );
                if n == 0 {
                    self.results_open = false;
                    ui.set_hidden(self.results, true);
                }
            }
        }
    }

    fn open_hit(&mut self, ui: &mut Ui, key: u64) {
        let hit = ui.get(self.results).and_then(|t| {
            usize::try_from(key)
                .ok()
                .and_then(|k| t.model().rows.get(k).cloned())
        });
        let Some(h) = hit else { return };
        let target = Target {
            path: h.path.clone(),
            line: Some(h.line + 1),
            col: Some(h.col + 1),
            top: None,
        };
        if !self.open(ui, OpenReq::new(target)) {
            return;
        }
        let (line, col, len) = (h.line, h.col, h.len);
        self.with_view(ui, |t| {
            let a = t.offset_at(line, col);
            let b = t.offset_at(line, col + len);
            t.select(a..b);
            true
        });
    }

    pub fn dialog_result(&mut self, ui: &mut Ui, p: Pending, r: rot_ui::DialogResult) {
        match p {
            Pending::SaveAs { id, encoding } => {
                let path = r
                    .is(rot_ui::FILE_OK)
                    .then(|| r.paths().into_iter().next())
                    .flatten();
                let Some(path) = path else {
                    if self.chain_front(id) {
                        self.chain = None;
                    }
                    return;
                };
                let Some(idx) = self.index_of(id) else { return };
                self.assign_path(ui, idx, path);
                let _ = encoding;
                let flow = self.save(
                    ui,
                    idx,
                    SaveOpts {
                        overwrite: true,
                        lossy: false,
                    },
                );
                self.chain_resume(ui, id, flow);
            }
            Pending::Overwrite(id) => {
                let Some(idx) = self.index_of(id) else { return };
                if r.is(rot_ui::MESSAGE_CONFIRM) {
                    let flow = self.save(
                        ui,
                        idx,
                        SaveOpts {
                            overwrite: true,
                            lossy: false,
                        },
                    );
                    self.chain_resume(ui, id, flow);
                } else if self.chain_front(id) {
                    self.chain = None;
                }
            }
            Pending::Lossy(id) => {
                let Some(idx) = self.index_of(id) else { return };
                if r.is(rot_ui::MESSAGE_CONFIRM) {
                    let flow = self.save(
                        ui,
                        idx,
                        SaveOpts {
                            overwrite: true,
                            lossy: true,
                        },
                    );
                    self.chain_resume(ui, id, flow);
                } else if self.chain_front(id) {
                    self.chain = None;
                }
            }
            Pending::OpenAnyway(mut req) => {
                if r.is(rot_ui::MESSAGE_CONFIRM) {
                    req.confirmed = true;
                    self.open(ui, req);
                }
            }
            Pending::DiscardReload { id, forced } => {
                if r.is(rot_ui::MESSAGE_CONFIRM)
                    && let Some(i) = self.index_of(id)
                {
                    self.reload_page(ui, i, forced);
                }
            }
            Pending::Open => {
                if r.is(rot_ui::FILE_OK) {
                    for path in r.paths() {
                        self.open(
                            ui,
                            OpenReq::new(Target {
                                path,
                                ..Target::default()
                            }),
                        );
                    }
                }
            }
            Pending::OpenFolder => {
                if r.is(rot_ui::FILE_OK)
                    && let Some(d) = r.paths().into_iter().next()
                {
                    self.folder = d;
                    self.load_folder(ui);
                    self.view.side = true;
                    ui.update(self.side, |s| s.set_collapsed(false));
                    self.refresh_status(ui);
                    self.save_session(ui);
                }
            }
            Pending::Goto => {
                if r.is(dialogs::OK) {
                    let line = r.number("line").map(|n| n as usize);
                    let col = r.number("column").map(|n| n as usize);
                    match line {
                        Some(l) => {
                            let i = self.active;
                            self.place(
                                ui,
                                i,
                                &Target {
                                    path: PathBuf::new(),
                                    line: Some(l),
                                    col,
                                    top: None,
                                },
                            );
                            self.caret_moved(ui, i);
                        }
                        None => self.problem(ui, "Choose a line number."),
                    }
                }
            }
            Pending::Print(path) => {
                if r.is(rot_ui::PRINT_OK) {
                    let job = rot_ui::PrintJob::from_result(&r);
                    self.say(ui, "Printing\u{2026}");
                    if let Some(w) = self.waker.clone()
                        && let Err(e) = w.spawn_job("print", move || {
                            rot_desktop::printers::submit(&path, &job.pages, job.copies)
                        })
                    {
                        self.problem(ui, format!("Cannot start the print worker: {e}."));
                    }
                }
            }
            Pending::QuickOpen(files) => {
                if r.is(rot_ui::QUICK_OK)
                    && let Some(path) = r.index(QUICK_KEY).and_then(|i| files.get(i))
                {
                    let mut req = OpenReq::new(Target {
                        path: path.clone(),
                        ..Target::default()
                    });
                    req.create = false;
                    self.open(ui, req);
                }
            }
            Pending::Palette(names) => {
                if r.is(rot_ui::QUICK_OK)
                    && let Some(name) = r.index(QUICK_KEY).and_then(|i| names.get(i))
                {
                    self.command(ui, name);
                }
            }
            Pending::Symbol(lines) => {
                if r.is(rot_ui::QUICK_OK)
                    && let Some(line) = r.index(QUICK_KEY).and_then(|i| lines.get(i))
                {
                    let i = self.active;
                    self.place(
                        ui,
                        i,
                        &Target {
                            path: PathBuf::new(),
                            line: Some(*line),
                            col: None,
                            top: None,
                        },
                    );
                    self.caret_moved(ui, i);
                }
            }
            Pending::Language => {
                if r.is(dialogs::OK)
                    && let Some(i) = r.index("choice")
                {
                    let mut items = vec![PLAIN.to_string()];
                    items.extend(self.sets.names());
                    if let Some(n) = items.get(i) {
                        let n = n.clone();
                        self.set_language(ui, &n);
                    }
                }
            }
            Pending::Reopen => {
                if r.is(dialogs::OK)
                    && let Some(c) = r
                        .index("choice")
                        .and_then(|i| encoding::LABELS.get(i))
                        .and_then(|l| Charset::parse(l))
                {
                    self.reload_active(ui, Some(c));
                }
            }
            Pending::SaveEncoding => {
                if r.is(dialogs::OK)
                    && let Some(c) = r
                        .index("choice")
                        .and_then(|i| encoding::LABELS.get(i))
                        .and_then(|l| Charset::parse(l))
                {
                    let i = self.active;
                    if let Some(p) = self.pages.get_mut(i) {
                        p.charset = c;
                        p.meta_dirty = true;
                    }
                    self.save(ui, i, SaveOpts::default());
                    self.refresh_status(ui);
                }
            }
            Pending::Indentation => {
                if r.is(dialogs::OK) {
                    let spaces = r.index("kind").unwrap_or(0) == 0;
                    let width = r.number("width").unwrap_or(4.0).clamp(1.0, 16.0) as u8;
                    let i = self.active;
                    if let Some(p) = self.pages.get_mut(i) {
                        p.indent = Some((spaces, width));
                    }
                    self.apply_options(ui, i);
                    self.refresh_status(ui);
                }
            }
            Pending::FindInFiles => {
                if r.is(dialogs::OK) {
                    let text = r.text("query").unwrap_or_default().to_string();
                    let folder = PathBuf::from(r.text("folder").unwrap_or_default());
                    let globs = r.text("globs").unwrap_or_default().to_string();
                    if !folder.is_dir() {
                        self.problem(ui, format!("{} is not a folder.", folder.display()));
                        return;
                    }
                    let opts = FindOpts {
                        case: r.bool("case").unwrap_or(false),
                        word: r.bool("word").unwrap_or(false),
                        regex: r.bool("regex").unwrap_or(false),
                        in_selection: false,
                    };
                    self.last_query = text.clone();
                    self.last_globs = globs.clone();
                    self.start_search(
                        ui,
                        Query {
                            text,
                            opts,
                            root: folder,
                            globs: search::globs(&globs),
                        },
                    );
                }
            }
        }
    }

    fn assign_path(&mut self, ui: &mut Ui, idx: usize, path: PathBuf) {
        let first = self
            .read_view(ui, idx, |t| {
                t.text().lines().next().unwrap_or("").to_string()
            })
            .unwrap_or_default();
        let syntax = self.sets.detect(Some(&path), &first);
        let rules = if self.cfg.editor.use_editorconfig {
            crate::editorconfig::rules(&path)
        } else {
            crate::editorconfig::Rules::default()
        };
        let dir = path.parent().map(std::path::Path::to_path_buf);
        let tip = path.display().to_string();
        let Some(p) = self.pages.get_mut(idx) else {
            return;
        };
        p.path = Some(path);
        p.syntax = syntax;
        p.rules = rules;
        p.stamp = None;
        if let Some(d) = dir {
            self.watch_dir(&d);
        }
        ui.update(self.tabs, |t| t.set_tooltip(idx, Some(tip)));
        self.apply_options(ui, idx);
        self.apply_highlighter(ui, idx);
    }
}
