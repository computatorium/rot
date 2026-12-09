//! The file dialog: open one or several files, save under a name, or pick a
//! folder, in a window of the app's own toolkit (no portal).
//!
//! ```ignore
//! let id = ui.open_file_dialog(
//!     FileDialog::open().multiple(true).title("Add pictures")
//!         .start(pictures).filter("Images", &["*.png", "*.jpg"]),
//! );
//! // Event::DialogClosed(id, r): r.is(OK) then r.paths()
//! ```
//!
//! The window is a [`SplitPane`] of *places* (Home, the XDG user folders
//! from `~/.config/user-dirs.dirs`, `/`, and mounted removable media under
//! `/run/media` and `/media`) and the folder's [`Table`] (name, size,
//! modified; folders first, sortable, type-ahead), with [`Breadcrumbs`] on
//! top. Ctrl+L (or typing `/` or `~`) turns the breadcrumbs into a path
//! field with Tab completion; Ctrl+H shows hidden files; Alt+Up goes to the
//! parent folder and F5 reads the folder again. Saving asks before it
//! replaces a file (the primary button turns into "Replace"); a name without
//! an extension gets the one of a filter that has exactly one.
//!
//! The pure parts (places, listing, sorting, completion, path resolution,
//! the decision on what the primary button does) are functions below and
//! tested without a window.

use crate::widget::{Constraint, MeasureCx, Measured};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::dialog::{
    ButtonRole, DialogButton, DialogId, DialogLogic, DialogSpec, DialogWidth, Finish, LogicOut,
    PATHS_KEY, Value,
};
use crate::layout::{Direction, Layout, Space};
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{
    Access, Container, CursorShape, Cx, Event, Id, ImeState, Input, Key, KeyPress, PaintCx, Widget,
    WidgetId,
};
use crate::widgets::{
    Breadcrumbs, Button, Cell, Column, ColumnWidth, ComboBox, Label, List, ListRow, SortDir,
    SplitPane, Table, TableModel, TextInput,
};

/// Button ids of the dialog's result (`r.is(FILE_OK)`).
pub const FILE_CANCEL: u32 = 0;
pub const FILE_OK: u32 = 1;

/// Entries read from one folder, at most (a folder with more shows the
/// first ones and says so).
const MAX_ENTRIES: usize = 100_000;

// ── the public spec ─────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Open { multiple: bool },
    Save,
    Folder,
}

/// A named set of file name patterns (`*.png`, `*.tar.*`; case-insensitive,
/// `*` and `?`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<String>,
}

impl Filter {
    pub fn new(name: impl Into<String>, patterns: &[&str]) -> Filter {
        Filter {
            name: name.into(),
            patterns: patterns.iter().map(|p| (*p).to_string()).collect(),
        }
    }
    /// Whether `name` is shown under this filter (no patterns: everything).
    pub fn matches(&self, name: &str) -> bool {
        self.patterns.is_empty() || self.patterns.iter().any(|p| glob_match(p, name))
    }
    /// The extension to add to a name without one: the filter's single
    /// `*.ext` pattern.
    pub fn default_extension(&self) -> Option<&str> {
        match self.patterns.as_slice() {
            [p] => p
                .strip_prefix("*.")
                .filter(|e| !e.contains(['*', '?', '.'])),
            _ => None,
        }
    }
    fn label(&self) -> String {
        if self.patterns.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.patterns.join(", "))
        }
    }
}

/// `*` (any run) and `?` (any one character), case-insensitive.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.split_first() {
            None => n.is_empty(),
            Some(('*', rest)) => (0..=n.len()).any(|i| n.get(i..).is_some_and(|n| go(rest, n))),
            Some(('?', rest)) => n.split_first().is_some_and(|(_, n)| go(rest, n)),
            Some((c, rest)) => n.split_first().is_some_and(|(x, n)| x == c && go(rest, n)),
        }
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    go(&p, &n)
}

/// What to ask the user for; open it with [`Ui::open_file_dialog`].
#[derive(Clone, Debug)]
pub struct FileDialog {
    mode: Mode,
    title: Option<String>,
    start: Option<PathBuf>,
    suggested: String,
    filters: Vec<Filter>,
}

impl FileDialog {
    /// Choose an existing file.
    pub fn open() -> FileDialog {
        FileDialog::new(Mode::Open { multiple: false }, String::new())
    }
    /// Choose where to save, starting from `suggested_name`.
    pub fn save(suggested_name: impl Into<String>) -> FileDialog {
        FileDialog::new(Mode::Save, suggested_name.into())
    }
    /// Choose a folder.
    pub fn folder() -> FileDialog {
        FileDialog::new(Mode::Folder, String::new())
    }
    fn new(mode: Mode, suggested: String) -> FileDialog {
        FileDialog {
            mode,
            title: None,
            start: None,
            suggested,
            filters: Vec::new(),
        }
    }
    /// Allow several files (open mode only).
    pub fn multiple(mut self, yes: bool) -> FileDialog {
        if let Mode::Open { multiple } = &mut self.mode {
            *multiple = yes;
        }
        self
    }
    pub fn title(mut self, t: impl Into<String>) -> FileDialog {
        self.title = Some(t.into());
        self
    }
    /// The folder to start in (default: the process's working directory,
    /// else the home folder).
    pub fn start(mut self, dir: impl Into<PathBuf>) -> FileDialog {
        self.start = Some(dir.into());
        self
    }
    /// Add a filter; the first one is active at the start. Without any, all
    /// files show.
    pub fn filter(mut self, name: impl Into<String>, patterns: &[&str]) -> FileDialog {
        self.filters.push(Filter::new(name, patterns));
        self
    }

    /// The dialog window description.
    fn into_spec(self) -> DialogSpec {
        let (title, ok) = match self.mode {
            Mode::Open { multiple: false } => ("Open File", "Open"),
            Mode::Open { multiple: true } => ("Open Files", "Open"),
            Mode::Save => ("Save File", "Save"),
            Mode::Folder => ("Select Folder", "Select"),
        };
        let title = self.title.clone().unwrap_or_else(|| title.to_string());
        let logic = FileLogic::new(self, ok);
        DialogSpec::with_logic(title, Box::new(logic))
            .width(DialogWidth::Wide)
            .button(DialogButton::new(FILE_CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(FILE_OK, ok, ButtonRole::Primary))
    }
}

impl Ui {
    /// Open a file dialog; the answer is [`Event::DialogClosed`] with
    /// [`FILE_OK`] and `r.paths()`, or [`FILE_CANCEL`].
    pub fn open_file_dialog(&mut self, spec: FileDialog) -> DialogId {
        self.open_dialog(spec.into_spec())
    }
}

// ── places ──────────────────────────────────────────────────────────────

/// A shortcut in the dialog's sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

/// `XDG_*_DIR="$HOME/x"` lines of `user-dirs.dirs`: (key without the
/// `XDG_` / `_DIR`, absolute path).
pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once('=')?;
            let key = k.trim().strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            let v = v.trim().trim_matches('"');
            let path = match v.strip_prefix("$HOME") {
                Some("") => home.to_path_buf(),
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None if v.starts_with('/') => PathBuf::from(v),
                None => return None,
            };
            Some((key.to_string(), path))
        })
        .collect()
}

/// The sidebar: Home, the user folders that exist, the file system and
/// each mounted medium in `media`.
pub fn places(home: &Path, user_dirs: &[(String, PathBuf)], media: &[PathBuf]) -> Vec<Place> {
    let mut v = vec![Place {
        name: "Home".into(),
        icon: "user-home",
        path: home.to_path_buf(),
    }];
    for (key, name, icon) in [
        ("DESKTOP", "Desktop", "user-desktop"),
        ("DOCUMENTS", "Documents", "folder-documents"),
        ("DOWNLOAD", "Downloads", "folder-download"),
        ("MUSIC", "Music", "folder-music"),
        ("PICTURES", "Pictures", "folder-pictures"),
        ("VIDEOS", "Videos", "folder-videos"),
    ] {
        if let Some((_, p)) = user_dirs.iter().find(|(k, _)| k == key)
            && p != home
            && p.is_dir()
        {
            v.push(Place {
                name: name.into(),
                icon,
                path: p.clone(),
            });
        }
    }
    v.push(Place {
        name: "File System".into(),
        icon: "drive-harddisk",
        path: PathBuf::from("/"),
    });
    for m in media {
        let name = m.file_name().map_or_else(
            || m.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        v.push(Place {
            name,
            icon: "drive-removable-media",
            path: m.clone(),
        });
    }
    v
}

/// Mounted removable media: the folders under `/run/media/$USER` and
/// `/media/$USER`.
fn media_mounts() -> Vec<PathBuf> {
    let Some(user) = std::env::var_os("USER").or_else(|| std::env::var_os("LOGNAME")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for root in ["/run/media", "/media"] {
        let Ok(rd) = std::fs::read_dir(Path::new(root).join(&user)) else {
            continue;
        };
        let mut v: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

fn home_dir() -> PathBuf {
    rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"))
}

fn system_places(home: &Path) -> Vec<Place> {
    let cfg = rot_sys::fsutil::xdg_config_home().unwrap_or_else(|_| home.join(".config"));
    let text =
        rot_sys::fsutil::read_capped(&cfg.join("user-dirs.dirs"), 1 << 20).unwrap_or_default();
    places(home, &parse_user_dirs(&text, home), &media_mounts())
}

// ── listing ─────────────────────────────────────────────────────────────

/// One row of the folder table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Stable for the life of one listing.
    pub id: u64,
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Seconds since the epoch (0 when unknown).
    pub modified: i64,
}

/// What a listing shows.
#[derive(Clone, Copy)]
pub struct ListOpts<'a> {
    pub hidden: bool,
    /// Files are shown only if they match (folders always are).
    pub filter: Option<&'a Filter>,
    /// Folder mode: no files at all.
    pub dirs_only: bool,
}

/// The entries of `dir` per `opts`, plus whether more were left out.
pub fn read_entries(dir: &Path, opts: ListOpts<'_>) -> std::io::Result<(Vec<FileEntry>, bool)> {
    let mut out = Vec::new();
    let mut truncated = false;
    for (n, e) in std::fs::read_dir(dir)?.enumerate() {
        let Ok(e) = e else { continue };
        if n >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !opts.hidden && name.starts_with('.') {
            continue;
        }
        // Follow links; a broken link is listed as a file.
        let md = e
            .metadata()
            .or_else(|_| std::fs::symlink_metadata(e.path()));
        let (is_dir, size, modified) = match &md {
            Ok(m) => (
                m.is_dir()
                    || (m.file_type().is_symlink()
                        && std::fs::metadata(e.path()).is_ok_and(|t| t.is_dir())),
                if m.is_dir() { 0 } else { m.len() },
                m.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64),
            ),
            Err(_) => (false, 0, 0),
        };
        if !is_dir && (opts.dirs_only || opts.filter.is_some_and(|f| !f.matches(&name))) {
            continue;
        }
        out.push(FileEntry {
            id: out.len() as u64,
            name,
            dir: is_dir,
            size,
            modified,
        });
    }
    Ok((out, truncated))
}

/// Folders first, then by `column` (0 name, 1 size, 2 modified), ties by
/// name; `dir` flips the order within each group.
pub fn sort_entries(v: &mut [FileEntry], column: usize, dir: SortDir) {
    let by_name = |a: &FileEntry, b: &FileEntry| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    v.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| {
            let o = match column {
                1 if !a.dir => a.size.cmp(&b.size).then_with(|| by_name(a, b)),
                2 => a.modified.cmp(&b.modified).then_with(|| by_name(a, b)),
                _ => by_name(a, b),
            };
            if dir == SortDir::Desc { o.reverse() } else { o }
        })
    });
}

/// The folder table's data. The size and date texts are formatted when the
/// listing arrives, so painting a row borrows them and allocates nothing.
pub struct FileModel {
    entries: Vec<FileEntry>,
    /// Size and modified-time text of `entries`, same order.
    texts: Vec<(String, String)>,
    index: HashMap<u64, usize>,
}

impl FileModel {
    fn new() -> FileModel {
        FileModel {
            entries: Vec::new(),
            texts: Vec::new(),
            index: HashMap::new(),
        }
    }
    fn set(&mut self, entries: Vec<FileEntry>) {
        self.entries = entries;
        self.reindex();
    }
    /// Rebuild the key index and the cell texts after `entries` changed.
    fn reindex(&mut self) {
        self.index = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id, i))
            .collect();
        self.texts = self
            .entries
            .iter()
            .map(|e| {
                let size = if e.dir {
                    String::new()
                } else {
                    rot_core::fmt::bytes(e.size)
                };
                let when = if e.modified == 0 {
                    String::new()
                } else {
                    rot_core::fmt::datetime(e.modified)
                };
                (size, when)
            })
            .collect();
    }
    fn get(&self, key: u64) -> Option<&FileEntry> {
        self.index.get(&key).and_then(|i| self.entries.get(*i))
    }
}

impl TableModel for FileModel {
    fn len(&self) -> usize {
        self.entries.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.entries.get(row).map_or(0, |e| e.id)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.index.get(&key).copied()
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let (Some(e), Some((size, when))) = (self.entries.get(row), self.texts.get(row)) else {
            return Cell::default();
        };
        match column {
            0 => Cell::text(e.name.as_str()),
            1 => Cell::text(size.as_str()),
            _ => Cell::text(when.as_str()),
        }
    }
    fn icon(&self, row: usize) -> Option<Cow<'_, str>> {
        let dir = self.entries.get(row)?.dir;
        Some(Cow::Borrowed(if dir { "folder" } else { "text-x-generic" }))
    }
}

// ── paths ───────────────────────────────────────────────────────────────

/// `path` without `.` and `..` components (looked at, not followed).
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// What the user typed in the path field: `~`, `~/x`, absolute or relative
/// to `cwd`.
pub fn resolve(text: &str, cwd: &Path, home: &Path) -> PathBuf {
    let t = text.trim();
    let p = if t == "~" {
        home.to_path_buf()
    } else if let Some(rest) = t.strip_prefix("~/") {
        home.join(rest)
    } else if t.starts_with('/') {
        PathBuf::from(t)
    } else {
        cwd.join(t)
    };
    normalize(&p)
}

/// Breadcrumb labels of an absolute path: `/` then each component.
pub fn segments(path: &Path) -> Vec<String> {
    let mut v = vec!["/".to_string()];
    v.extend(path.components().filter_map(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
        _ => None,
    }));
    v
}

/// The folder shown by segment `i` of [`segments`] of `path`.
pub fn path_of_segment(path: &Path, i: usize) -> PathBuf {
    let mut p = PathBuf::from("/");
    p.extend(
        path.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_os_string()),
                _ => None,
            })
            .take(i),
    );
    p
}

/// The result of completing the path field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// The text to show now.
    pub text: String,
    /// Every name that matched the typed prefix (folders end in `/`).
    pub candidates: Vec<String>,
}

/// Complete the last component of `text`: the longest prefix shared by every
/// entry that starts with it (a single folder gets its `/`).
pub fn complete(text: &str, cwd: &Path, home: &Path, dirs_only: bool) -> Completion {
    let (head, prefix) = match text.rfind('/') {
        Some(i) => (&text[..=i], &text[i + 1..]),
        None => ("", text),
    };
    let dir = if head.is_empty() {
        cwd.to_path_buf()
    } else {
        resolve(head, cwd, home)
    };
    let mut names: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.path().is_dir();
            let shown = prefix.starts_with('.') || !name.starts_with('.');
            (shown && name.starts_with(prefix) && (is_dir || !dirs_only)).then_some((name, is_dir))
        })
        .collect();
    names.sort_by_cached_key(|a| a.0.to_lowercase());
    let common = names
        .iter()
        .map(|(n, _)| n.as_str())
        .reduce(|a, b| {
            let n = a
                .char_indices()
                .zip(b.chars())
                .take_while(|((_, x), y)| x == y)
                .last()
                .map_or(0, |((i, c), _)| i + c.len_utf8());
            &a[..n]
        })
        .unwrap_or(prefix)
        .to_string();
    let mut out = format!("{head}{common}");
    if let [(only, true)] = names.as_slice()
        && *only == common
    {
        out.push('/');
    }
    Completion {
        text: out,
        candidates: names
            .into_iter()
            .map(|(n, d)| if d { format!("{n}/") } else { n })
            .collect(),
    }
}

// ── what the primary button does ────────────────────────────────────────

/// How a dialog ends when the primary button is pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Done with these paths.
    Accept(Vec<PathBuf>),
    /// Show this folder instead.
    Enter(PathBuf),
    /// The file exists: ask before replacing it (the path to replace).
    Confirm(PathBuf),
    /// Cannot be used: say why.
    Refuse(String),
}

/// What pressing the primary button means for the selection (`picked`:
/// names and folder-ness of the selected rows) and, when saving, the name
/// field. `confirmed` is the file the user already agreed to replace.
pub(crate) fn decide(
    mode: Mode,
    cwd: &Path,
    picked: &[(String, bool)],
    name: &str,
    confirmed: Option<&Path>,
    default_ext: Option<&str>,
    home: &Path,
) -> Verdict {
    match mode {
        Mode::Open { .. } => match picked {
            [] => Verdict::Refuse("Choose a file".into()),
            [(n, true)] => Verdict::Enter(cwd.join(n)),
            many => {
                let files: Vec<PathBuf> = many
                    .iter()
                    .filter(|(_, d)| !*d)
                    .map(|(n, _)| cwd.join(n))
                    .collect();
                if files.is_empty() {
                    Verdict::Refuse("Choose a file".into())
                } else {
                    Verdict::Accept(files)
                }
            }
        },
        Mode::Folder => match picked {
            [(n, true)] => Verdict::Accept(vec![cwd.join(n)]),
            _ => Verdict::Accept(vec![cwd.to_path_buf()]),
        },
        Mode::Save => {
            let name = name.trim();
            if name.is_empty() {
                return Verdict::Refuse("Type a file name".into());
            }
            let mut p = resolve(name, cwd, home);
            if p.is_dir() {
                return Verdict::Enter(p);
            }
            let Some(file) = p.file_name().map(|f| f.to_string_lossy().into_owned()) else {
                return Verdict::Refuse("Type a file name".into());
            };
            if let Some(ext) = default_ext
                && !file.contains('.')
            {
                p.set_file_name(format!("{file}.{ext}"));
            }
            if !p.parent().is_some_and(Path::is_dir) {
                return Verdict::Refuse(format!(
                    "The folder {} does not exist",
                    p.parent()
                        .map_or(String::new(), |d| d.display().to_string())
                ));
            }
            if p.exists() && confirmed != Some(p.as_path()) {
                return Verdict::Confirm(p);
            }
            Verdict::Accept(vec![p])
        }
    }
}

// ── the path field ──────────────────────────────────────────────────────

const CMD_COMPLETE: &str = "file_dialog.complete";

/// A [`TextInput`] that also takes Tab, to complete the path.
struct PathField(TextInput);

impl Widget for PathField {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        self.0.measure(cx, c)
    }
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.0.paint(cx);
    }
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Key(KeyPress {
            key: Key::Tab,
            mods,
            ..
        }) = ev
            && !mods.shift
            && !mods.ctrl
            && !mods.alt
        {
            cx.emit(Event::Command(CMD_COMPLETE.into()));
            return true;
        }
        self.0.input(cx, ev)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn cursor(&self) -> CursorShape {
        self.0.cursor()
    }
    fn invalidate(&mut self) {
        self.0.invalidate();
    }
    fn ime(&self) -> Option<ImeState> {
        self.0.ime()
    }
    fn access(&self) -> Access {
        let mut a = self.0.access();
        a.label = Some("Location".into());
        a
    }
}

// ── the dialog's logic ──────────────────────────────────────────────────

struct Ids {
    crumbs: Id<Breadcrumbs>,
    path: Id<PathField>,
    places: Id<List>,
    table: Id<Table<FileModel>>,
    name: Option<Id<TextInput>>,
    filter: Option<Id<ComboBox>>,
    hint: Id<Label>,
}

struct FileLogic {
    mode: Mode,
    suggested: String,
    filters: Vec<Filter>,
    ok_label: &'static str,
    cwd: PathBuf,
    home: PathBuf,
    places: Vec<Place>,
    show_hidden: bool,
    filter: usize,
    sort: (usize, SortDir),
    confirm: Option<PathBuf>,
    path_mode: bool,
    primary: Option<Id<Button>>,
    ids: Option<Ids>,
}

impl FileLogic {
    fn new(d: FileDialog, ok_label: &'static str) -> FileLogic {
        let home = home_dir();
        let start = d
            .start
            .filter(|p| p.is_dir())
            .or_else(|| std::env::current_dir().ok().filter(|p| p.is_dir()))
            .unwrap_or_else(|| home.clone());
        FileLogic {
            mode: d.mode,
            suggested: d.suggested,
            filters: d.filters,
            ok_label,
            cwd: normalize(&start),
            places: system_places(&home),
            home,
            show_hidden: false,
            filter: 0,
            sort: (0, SortDir::Asc),
            confirm: None,
            path_mode: false,
            primary: None,
            ids: None,
        }
    }

    fn filter(&self) -> Option<&Filter> {
        self.filters.get(self.filter)
    }

    /// Read `dir` into the table and make it the current folder.
    fn go(&mut self, ui: &mut Ui, dir: PathBuf) {
        let opts = ListOpts {
            hidden: self.show_hidden,
            filter: self.filters.get(self.filter),
            dirs_only: self.mode == Mode::Folder,
        };
        let (mut entries, truncated) = match read_entries(&dir, opts) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("Cannot open {}: {}", dir.display(), e);
                self.hint(ui, &msg, Tone::Urgent);
                return;
            }
        };
        sort_entries(&mut entries, self.sort.0, self.sort.1);
        self.cwd = dir;
        self.confirm = None;
        let Some(ids) = &self.ids else { return };
        let (table, crumbs, list, hint) = (ids.table, ids.crumbs, ids.places, ids.hint);
        let segs = segments(&self.cwd);
        ui.update(crumbs, |c| c.set_value(segs));
        let here = self.places.iter().position(|p| p.path == self.cwd);
        ui.update(list, |l| l.set_value(here));
        if let Some(t) = ui.get_mut(table) {
            t.update(|m| m.set(entries));
            t.clear_selection();
            t.set_scroll_y(0.0);
        }
        if truncated {
            let msg = format!("Showing the first {MAX_ENTRIES} entries");
            self.hint(ui, &msg, Tone::Muted);
        } else {
            ui.update(hint, |h| h.set_text(""));
            ui.set_hidden(hint, true);
        }
        self.leave_path_mode(ui);
        self.refresh(ui);
    }

    fn hint(&self, ui: &mut Ui, text: &str, tone: Tone) {
        let Some(ids) = &self.ids else { return };
        let h = ids.hint;
        ui.update(h, |l| {
            let a = l.set_tone(tone);
            let b = l.set_text(text);
            a || b
        });
        ui.set_hidden(h, text.is_empty());
    }

    fn picked(&self, ui: &Ui) -> Vec<(String, bool)> {
        let Some(ids) = &self.ids else {
            return Vec::new();
        };
        let Some(t) = ui.get(ids.table) else {
            return Vec::new();
        };
        t.selected_keys()
            .into_iter()
            .filter_map(|k| t.model().get(k).map(|e| (e.name.clone(), e.dir)))
            .collect()
    }

    fn name_text(&self, ui: &Ui) -> String {
        self.ids
            .as_ref()
            .and_then(|i| i.name)
            .and_then(|n| ui.get(n))
            .map_or(String::new(), |n| n.value().to_string())
    }

    fn verdict(&self, ui: &Ui) -> Verdict {
        decide(
            self.mode,
            &self.cwd,
            &self.picked(ui),
            &self.name_text(ui),
            self.confirm.as_deref(),
            self.filter().and_then(Filter::default_extension),
            &self.home,
        )
    }

    /// Button label and whether it may be pressed.
    fn refresh(&mut self, ui: &mut Ui) {
        let Some(p) = self.primary else { return };
        let (label, enabled) = match self.mode {
            Mode::Save => (
                if self.confirm.is_some() {
                    "Replace"
                } else {
                    self.ok_label
                },
                !self.name_text(ui).trim().is_empty(),
            ),
            Mode::Open { .. } => (self.ok_label, !self.picked(ui).is_empty()),
            Mode::Folder => (self.ok_label, true),
        };
        ui.update(p, |b| b.set_label(label));
        ui.set_disabled(p, !enabled);
    }

    fn enter_path_mode(&mut self, ui: &mut Ui, text: &str) {
        let Some(ids) = &self.ids else { return };
        let (crumbs, path) = (ids.crumbs, ids.path);
        self.path_mode = true;
        ui.set_hidden(crumbs, true);
        ui.set_hidden(path, false);
        let t = text.to_string();
        ui.update(path, |p| p.0.set_value(t));
        ui.set_focus(Some(path.id()));
    }

    fn leave_path_mode(&mut self, ui: &mut Ui) {
        if !self.path_mode {
            return;
        }
        let Some(ids) = &self.ids else { return };
        let (crumbs, path, table) = (ids.crumbs, ids.path, ids.table);
        self.path_mode = false;
        ui.set_hidden(path, true);
        ui.set_hidden(crumbs, false);
        ui.set_focus(Some(table.id()));
    }

    fn submit_path(&mut self, ui: &mut Ui) -> LogicOut {
        let Some(ids) = &self.ids else {
            return LogicOut::Handled;
        };
        let text = ui
            .get(ids.path)
            .map_or(String::new(), |p| p.0.value().to_string());
        let p = resolve(&text, &self.cwd, &self.home);
        if p.is_dir() {
            self.go(ui, p);
            return LogicOut::Handled;
        }
        match (self.mode, p.exists(), p.parent()) {
            (Mode::Open { .. }, true, Some(dir)) => {
                // Show the folder with the file selected; Enter again opens.
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                self.go(ui, dir.to_path_buf());
                if let (Some(n), Some(ids)) = (name, &self.ids) {
                    let t = ids.table;
                    if let Some(t) = ui.get_mut(t)
                        && let Some(r) = t.model().entries.iter().position(|e| e.name == n)
                    {
                        t.select_row(r);
                    }
                    self.refresh(ui);
                }
                LogicOut::Handled
            }
            (Mode::Save, _, Some(dir)) if dir.is_dir() => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.go(ui, dir.to_path_buf());
                if let Some(n) = self.ids.as_ref().and_then(|i| i.name) {
                    ui.update(n, |t| t.set_value(name));
                    ui.set_focus(Some(n.id()));
                }
                self.refresh(ui);
                LogicOut::Handled
            }
            _ => {
                self.hint(ui, &format!("{} does not exist", p.display()), Tone::Urgent);
                LogicOut::Handled
            }
        }
    }

    fn complete_path(&mut self, ui: &mut Ui) {
        let Some(ids) = &self.ids else { return };
        let path = ids.path;
        let text = ui
            .get(path)
            .map_or(String::new(), |p| p.0.value().to_string());
        let c = complete(&text, &self.cwd, &self.home, self.mode == Mode::Folder);
        ui.update(path, |p| p.0.set_value(c.text.clone()));
        if c.candidates.len() > 1 {
            let list = c
                .candidates
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join("   ");
            let more = if c.candidates.len() > 12 {
                "   \u{2026}"
            } else {
                ""
            };
            self.hint(ui, &format!("{list}{more}"), Tone::Muted);
        } else {
            self.hint(ui, "", Tone::Muted);
        }
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> LogicOut {
        let m = k.mods;
        match k.key {
            Key::Char('l') if m.ctrl && !m.alt => {
                let t = format!("{}/", self.cwd.display()).replace("//", "/");
                self.enter_path_mode(ui, &t);
                LogicOut::Handled
            }
            Key::Char('h') if m.ctrl && !m.alt => {
                self.show_hidden = !self.show_hidden;
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            Key::Up if m.alt => {
                if let Some(p) = self.cwd.parent() {
                    self.go(ui, p.to_path_buf());
                }
                LogicOut::Handled
            }
            Key::Home if m.alt => {
                self.go(ui, self.home.clone());
                LogicOut::Handled
            }
            Key::F(5) => {
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            _ => match k.text.as_deref() {
                Some(t @ ("/" | "~")) if !m.ctrl && !m.alt => {
                    self.enter_path_mode(ui, t);
                    LogicOut::Handled
                }
                _ => LogicOut::Pass,
            },
        }
    }
}

impl DialogLogic for FileLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, primary: Option<Id<Button>>) {
        self.primary = primary;
        let m = ui.theme().metrics;
        let top = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let crumbs = ui.add(
            top,
            Breadcrumbs::new(segments(&self.cwd)),
            Layout::default().grow(1.0),
        );
        let path = ui.add(
            top,
            PathField(TextInput::new().placeholder("Type a path")),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(path, true);

        let split = ui.add(
            body,
            SplitPane::new(Direction::Row)
                .position(m.control_h * 7.0)
                .min(m.control_h * 4.0, m.control_h * 12.0),
            Layout::default().grow(1.0),
        );
        let rows: Vec<ListRow> = self
            .places
            .iter()
            .map(|p| ListRow::new(p.name.clone()).icon(p.icon))
            .collect();
        let places = ui.add(
            split,
            List::new(rows).activate_on_click(true).visible_rows(12),
            Layout::default(),
        );
        let main = ui.add(split, Container::new(), Layout::column().gap(Space::Sm));
        let columns = vec![
            Column::new("Name")
                .width(ColumnWidth::Fr(1.0))
                .min_chars(16.0)
                .sortable(true),
            Column::new("Size").chars(12.0).numeric(true).sortable(true),
            Column::new("Modified").chars(20.0).sortable(true),
        ];
        let multiple = matches!(self.mode, Mode::Open { multiple: true });
        let table = ui.add(
            main,
            Table::new(columns, FileModel::new())
                .multi(multiple)
                .visible_rows(12)
                .with_sort(self.sort.0, self.sort.1),
            Layout::default().grow(1.0),
        );
        let hint = ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Muted),
            Layout::default(),
        );
        ui.set_hidden(hint, true);

        let bottom = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let name = (self.mode == Mode::Save).then(|| {
            ui.add(bottom, Label::new("Name"), Layout::default());
            let mut t = TextInput::new();
            let stem = self
                .suggested
                .rfind('.')
                .filter(|i| *i > 0)
                .unwrap_or(self.suggested.len());
            t.set_value(self.suggested.clone());
            t.select(0..stem);
            ui.add(bottom, t, Layout::default().grow(1.0))
        });
        if name.is_none() {
            ui.add(bottom, Container::new(), Layout::row().grow(1.0));
        }
        let filter = (!self.filters.is_empty()).then(|| {
            let items: Vec<String> = self.filters.iter().map(Filter::label).collect();
            ui.add(
                bottom,
                ComboBox::new(items, Some(0)),
                Layout::default().min_w(m.dialog_narrow / 2.0),
            )
        });
        self.ids = Some(Ids {
            crumbs,
            path,
            places,
            table,
            name,
            filter,
            hint,
        });
        self.go(ui, self.cwd.clone());
        ui.set_focus(Some(name.map_or(table.id(), |n| n.id())));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Some(ids) = &self.ids else {
            return LogicOut::Pass;
        };
        let (crumbs, path, places, table, name, filter) = (
            ids.crumbs.id(),
            ids.path.id(),
            ids.places.id(),
            ids.table.id(),
            ids.name.map(|n| n.id()),
            ids.filter.map(|f| f.id()),
        );
        match e {
            Event::SelectionChanged(id, i) if *id == crumbs => {
                let p = path_of_segment(&self.cwd, *i);
                self.go(ui, p);
                LogicOut::Handled
            }
            Event::SelectionChanged(id, i) if Some(*id) == filter => {
                self.filter = *i;
                self.go(ui, self.cwd.clone());
                LogicOut::Handled
            }
            Event::Activated(id, i) if *id == places => {
                if let Some(p) = self.places.get(*i) {
                    let to = p.path.clone();
                    self.go(ui, to);
                }
                LogicOut::Handled
            }
            Event::RowSelected(id, key) if *id == table => {
                self.confirm = None;
                if self.mode == Mode::Save
                    && let (Some(k), Some(n), Some(tid)) =
                        (key, ids_name(self), self.ids.as_ref().map(|i| i.table))
                {
                    let picked = ui
                        .get(tid)
                        .and_then(|t| t.model().get(*k).filter(|e| !e.dir).map(|e| e.name.clone()));
                    if let Some(nm) = picked {
                        ui.update(n, |t| t.set_value(nm));
                    }
                }
                self.refresh(ui);
                LogicOut::Handled
            }
            Event::RowActivated(id, key) if *id == table => {
                let entry = self
                    .ids
                    .as_ref()
                    .and_then(|i| ui.get(i.table))
                    .and_then(|t| t.model().get(*key).cloned());
                match entry {
                    Some(e) if e.dir => {
                        let to = self.cwd.join(&e.name);
                        self.go(ui, to);
                        LogicOut::Handled
                    }
                    Some(e) if self.mode != Mode::Folder => {
                        // The activated row is the selection the primary
                        // button then acts on.
                        if let Some(ids) = &self.ids
                            && let Some(t) = ui.get_mut_quiet(ids.table)
                            && let Some(r) = t.model().row_of_key(*key)
                        {
                            t.select_row(r);
                        }
                        if let Some(n) = ids_name(self) {
                            ui.update(n, |t| t.set_value(e.name.clone()));
                        }
                        self.refresh(ui);
                        LogicOut::Accept
                    }
                    _ => LogicOut::Handled,
                }
            }
            Event::SortRequested(id, col, dir) if *id == table => {
                self.sort = (*col, *dir);
                let (c, d) = self.sort;
                if let Some(ids) = &self.ids
                    && let Some(t) = ui.get_mut(ids.table)
                {
                    t.update(|m| {
                        sort_entries(&mut m.entries, c, d);
                        m.reindex();
                    });
                    t.set_sort(Some((c, d)));
                }
                LogicOut::Handled
            }
            Event::Submitted(id) if *id == path => self.submit_path(ui),
            Event::Submitted(id) if Some(*id) == name => {
                if matches!(self.verdict(ui), Verdict::Refuse(_)) {
                    LogicOut::Handled
                } else {
                    LogicOut::Accept
                }
            }
            Event::Changed(id) if Some(*id) == name => {
                self.confirm = None;
                self.hint(ui, "", Tone::Muted);
                self.refresh(ui);
                LogicOut::Handled
            }
            Event::Changed(id) if *id == path => {
                self.hint(ui, "", Tone::Muted);
                LogicOut::Handled
            }
            Event::Command(c) if c.as_str() == CMD_COMPLETE => {
                self.complete_path(ui);
                LogicOut::Handled
            }
            Event::Cancel if self.path_mode => {
                self.leave_path_mode(ui);
                self.hint(ui, "", Tone::Muted);
                LogicOut::Handled
            }
            Event::Key(k) => self.key(ui, k),
            // Enter on the table acts as the primary button; the standard
            // handling does that for a Key event it is offered.
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        match self.verdict(ui) {
            Verdict::Accept(paths) => {
                Finish::Close(vec![(PATHS_KEY.to_string(), Value::Paths(paths))])
            }
            Verdict::Enter(dir) => {
                self.go(ui, dir);
                Finish::Stay
            }
            Verdict::Confirm(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.confirm = Some(p);
                self.hint(
                    ui,
                    &format!("{name} already exists. Press Replace to overwrite it."),
                    Tone::Warning,
                );
                self.refresh(ui);
                Finish::Stay
            }
            Verdict::Refuse(why) => {
                self.hint(ui, &why, Tone::Urgent);
                Finish::Stay
            }
        }
    }
}

fn ids_name(l: &FileLogic) -> Option<Id<TextInput>> {
    l.ids.as_ref().and_then(|i| i.name)
}

