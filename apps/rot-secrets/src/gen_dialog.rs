use rot_core::schema::{PathKind, Ty};
use rot_ui::fields::Field;
use rot_ui::standard::Component;
use rot_ui::{
    Align, Button, ButtonRole, ButtonStyle, Checkbox, ComboBox, Container, DialogButton, DialogId,
    DialogLogic, DialogSpec, DialogWidth, Event, Finish, Id, Label, Layout, LevelMeter, List,
    ListRow, LogicOut, MESSAGE_CONFIRM, MessageDialog, RadioGroup, Slider, Space, SpinBox,
    TextInput, Tone, Track, Ui, Value, WidgetId,
};
use rot_vault::generate::{
    self, Mode, Preset, Recipe, Repeats, Separator, SeparatorKind, SymbolSet, WordCase, WordList,
    presets_to_value, rating,
};
use rot_vault::genhistory;

use crate::dialogs;

pub const REGENERATE: u32 = 2;
pub const COPY: u32 = 3;
pub const PASSWORD: &str = "password";
pub const PRESET: &str = "preset";
pub const BITS: &str = "bits";
pub const HISTORY: &str = "history";
pub const CLEARED: &str = "cleared";

const PRESETS_KEY: &str = "generator.presets";
const BUILTIN_LABEL: &str = "Built-in list";
const SLIDER_MAX_LENGTH: f64 = 128.0;
const PIN_MIN: u32 = 4;
const PIN_MAX: u32 = 12;
const PIN_FALLBACK: f64 = 6.0;
const HISTORY_ROWS: usize = 4;
const HISTORY_SHOW: &str = "History";
const HISTORY_HIDE: &str = "Hide history";
const MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";
const CLASSES: [&str; 4] = [
    "Lower case letters",
    "Upper case letters",
    "Digits",
    "Symbols",
];

struct Pair {
    slider: Id<Slider>,
    spin: Id<SpinBox>,
}

struct Controls {
    output: Id<TextInput>,
    meter: Id<LevelMeter>,
    verdict: Id<Label>,
    note: Id<Label>,
    preset: Id<ComboBox>,
    save: Id<Button>,
    delete: Id<Button>,
    default: Id<Checkbox>,
    mode: Id<RadioGroup>,
    panels: Vec<Id<Container>>,
    length: Pair,
    uses: Vec<Id<Checkbox>>,
    mins: Vec<Id<SpinBox>>,
    symbols_chars: Id<ComboBox>,
    custom: Id<TextInput>,
    custom_min: Id<SpinBox>,
    exclude: Id<TextInput>,
    lookalike: Id<Checkbox>,
    repeats: Id<ComboBox>,
    words: Pair,
    sep_kind: Id<ComboBox>,
    sep_text: Id<TextInput>,
    case: Id<ComboBox>,
    add_digits: Id<SpinBox>,
    add_symbols: Id<SpinBox>,
    symbols_words: Id<ComboBox>,
    list: Field,
    pattern: Id<TextInput>,
    permute: Id<Checkbox>,
    pin: Pair,
    avoid: Id<Checkbox>,
    groups: Id<SpinBox>,
    inputs: Vec<WidgetId>,
}

struct State {
    component: Component,
    presets: Vec<Preset>,
    current: usize,
    recipe: Recipe,
    naming: Option<DialogId>,
    bits: f64,
}

struct HistoryUi {
    toggle: Id<Button>,
    section: Id<Container>,
    list: Id<List>,
    copy: Id<Button>,
    clear: Id<Button>,
}

struct History {
    shown: bool,
    open: bool,
    items: Vec<genhistory::Item>,
    ui: Option<HistoryUi>,
    pick: Option<usize>,
    clearing: Option<DialogId>,
    cleared: bool,
}

fn history_rows(items: &[genhistory::Item]) -> Vec<ListRow> {
    let now = rot_core::fmt::now();
    items
        .iter()
        .map(|i| {
            ListRow::new(MASK)
                .caption(format!("{}, {:.0} bits", i.preset, i.bits))
                .detail(rot_core::fmt::ago(i.at, now))
        })
        .collect()
}

impl History {
    fn build(&mut self, ui: &mut Ui, body: WidgetId) {
        let toggle = ui.add(
            body,
            Button::new(HISTORY_SHOW).style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        );
        let col = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        ui.set_hidden(col, true);
        let list = ui.add(
            col,
            List::new(history_rows(&self.items)).visible_rows(HISTORY_ROWS),
            Layout::default(),
        );
        let actions = row(ui, col);
        let copy = ui.add(
            actions,
            Button::new("Copy").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let clear = ui.add(
            actions,
            Button::new("Clear history").style(ButtonStyle::Compact),
            Layout::default(),
        );
        self.ui = Some(HistoryUi {
            toggle,
            section: col,
            list,
            copy,
            clear,
        });
        self.sync(ui);
    }

    fn sync(&self, ui: &mut Ui) {
        let Some(h) = &self.ui else { return };
        let empty = self.items.is_empty();
        ui.set_disabled(h.copy, empty);
        ui.set_disabled(h.clear, empty);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Some(h) = &self.ui else {
            return LogicOut::Pass;
        };
        match e {
            Event::Clicked(w) if *w == h.toggle.id() => {
                self.open = !self.open;
                ui.set_hidden(h.section, !self.open);
                let label = if self.open {
                    HISTORY_HIDE
                } else {
                    HISTORY_SHOW
                };
                ui.update(h.toggle, |b| b.set_label(label));
                LogicOut::Handled
            }
            Event::Clicked(w) if *w == h.copy.id() => {
                let at = ui.get(h.list).and_then(List::value).or(Some(0));
                self.pick = at.filter(|i| *i < self.items.len());
                if self.pick.is_some() {
                    LogicOut::Accept
                } else {
                    LogicOut::Handled
                }
            }
            Event::Clicked(w) if *w == h.clear.id() => {
                let spec = MessageDialog::confirm(
                    "Clear generator history",
                    "Forget every password this vault remembers from the generator? This cannot be undone.",
                    "Clear history",
                )
.destructive()
                .spec();
                self.clearing = Some(ui.open_dialog(spec));
                LogicOut::Handled
            }
            Event::DialogClosed(did, r) if self.clearing == Some(*did) => {
                self.clearing = None;
                if r.is(MESSAGE_CONFIRM) {
                    self.items.clear();
                    self.cleared = true;
                    ui.update(h.list, |l| l.set_rows(Vec::new()));
                    self.sync(ui);
                }
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn values(&self) -> Vec<(String, Value)> {
        let mut values = vec![(CLEARED.to_string(), Value::Bool(self.cleared))];
        if let Some(item) = self.pick.and_then(|i| self.items.get(i)) {
            values.push((
                HISTORY.to_string(),
                Value::Text(item.secret.expose().to_string()),
            ));
        }
        values
    }
}

struct Generator {
    state: State,
    controls: Option<Controls>,
    history: History,
}

fn grid(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    let w = ui.theme().metrics.form_label_w;
    ui.add(
        parent,
        Container::new(),
        Layout::grid_cols(&[Track::Px(w), Track::Fr(1.0)])
            .gap(Space::Sm)
            .align(Align::Center),
    )
}

fn row(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}

fn caption(ui: &mut Ui, grid: Id<Container>, text: &str) {
    ui.add(grid, Label::new(text), Layout::default());
}

fn spin(ui: &mut Ui, parent: Id<Container>, min: f64, max: f64) -> Id<SpinBox> {
    ui.add(
        parent,
        SpinBox::new(min, max, min).step(1.0),
        Layout::default(),
    )
}

fn pair(ui: &mut Ui, grid: Id<Container>, text: &str, slider: (f64, f64), spin_max: f64) -> Pair {
    caption(ui, grid, text);
    let r = row(ui, grid);
    let track = ui.add(
        r,
        Slider::new(slider.0, slider.1, slider.0)
            .step(1.0)
            .show_value(false),
        Layout::default().grow(1.0),
    );
    let spin = spin(ui, r, slider.0, spin_max);
    Pair {
        slider: track,
        spin,
    }
}

fn combo<S: Into<String>>(
    ui: &mut Ui,
    parent: impl Into<WidgetId>,
    items: impl IntoIterator<Item = S>,
) -> Id<ComboBox> {
    ui.add(
        parent,
        ComboBox::new(items, Some(0)),
        Layout::default().shrink(0.0),
    )
}

fn number(ui: &Ui, id: Id<SpinBox>) -> u32 {
    ui.get(id).map_or(0, |s| s.value() as u32)
}

fn text(ui: &Ui, id: Id<TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

fn checked(ui: &Ui, id: Id<Checkbox>) -> bool {
    ui.get(id).is_some_and(Checkbox::value)
}

fn chosen<T: Copy>(ui: &Ui, id: Id<ComboBox>, all: &[T]) -> Option<T> {
    ui.get(id)?.value().and_then(|i| all.get(i)).copied()
}

fn labels<T: Copy>(all: &[T], label: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|c| label(*c)).collect()
}

fn word_list_ty() -> Ty {
    Ty::Path {
        kind: PathKind::File,
        extensions: vec!["txt".to_string()],
        unset: Some(BUILTIN_LABEL.to_string()),
    }
}

impl Controls {
    fn build(ui: &mut Ui, body: WidgetId, presets: &[Preset]) -> Option<Controls> {
        let mut inputs: Vec<WidgetId> = Vec::new();
        let head = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        let output = ui.add(head, TextInput::new().mono(), Layout::default());
        ui.set_name(output, PASSWORD);
        let w = ui.theme().metrics.form_label_w;
        let gauge = ui.add(
            head,
            Container::new(),
            Layout::grid_cols(&[Track::Fr(1.0), Track::Px(w)])
                .gap(Space::Sm)
                .align(Align::Center),
        );
        let meter = ui.add(
            gauge,
            LevelMeter::new("Strength").levels(2.0, 2.0),
            Layout::default(),
        );
        let verdict = ui.add(gauge, Label::new(""), Layout::default());
        let note = ui.add(
            head,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(note, true);
        let top = grid(ui, body);
        caption(ui, top, "Preset");
        let prow = row(ui, top);
        let preset = ui.add(
            prow,
            ComboBox::new(presets.iter().map(|p| p.name.clone()), Some(0)),
            Layout::default().grow(1.0),
        );
        let save = ui.add(
            prow,
            Button::new("Save as\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let delete = ui.add(
            prow,
            Button::new("Delete").style(ButtonStyle::Compact),
            Layout::default(),
        );
        ui.add(top, Label::new(""), Layout::default());
        let default = ui.add(
            top,
            Checkbox::new("Use for new items", false),
            Layout::default(),
        );
        caption(ui, top, "Mode");
        let mode = ui.add(
            top,
            RadioGroup::new(labels(Mode::ALL, Mode::label), 0).horizontal(true),
            Layout::default(),
        );

        let panels: Vec<Id<Container>> = Mode::ALL.iter().map(|_| grid(ui, body)).collect();
        let panel = |m: Mode| panels.get(m.index()).copied().unwrap_or(top);

        let g = panel(Mode::Characters);
        let length = pair(ui, g, "Length", (4.0, SLIDER_MAX_LENGTH), 1024.0);
        let mut uses = Vec::new();
        let mut mins = Vec::new();
        let mut symbols_chars = None;
        for (i, name) in CLASSES.iter().enumerate() {
            caption(ui, g, name);
            let r = row(ui, g);
            uses.push(ui.add(r, Checkbox::new("Use", true), Layout::default()));
            ui.add(
                r,
                Label::new("at least").tone(Tone::Muted),
                Layout::default(),
            );
            mins.push(spin(ui, r, 0.0, 64.0));
            if i == 3 {
                symbols_chars = Some(combo(ui, r, labels(SymbolSet::ALL, SymbolSet::label)));
            }
        }
        let symbols_chars = symbols_chars?;
        caption(ui, g, "Extra characters");
        let r = row(ui, g);
        let custom = ui.add(r, TextInput::new(), Layout::default().grow(1.0));
        ui.add(
            r,
            Label::new("at least").tone(Tone::Muted),
            Layout::default(),
        );
        let custom_min = spin(ui, r, 0.0, 64.0);
        caption(ui, g, "Leave out");
        let r = row(ui, g);
        let exclude = ui.add(r, TextInput::new(), Layout::default().grow(1.0));
        let lookalike = ui.add(r, Checkbox::new("Look-alikes", false), Layout::default());
        caption(ui, g, "Repeats");
        let repeats = combo(ui, g, labels(Repeats::ALL, Repeats::label));

        let g = panel(Mode::Passphrase);
        let words = pair(ui, g, "Words", (2.0, 32.0), 32.0);
        caption(ui, g, "Separator");
        let r = row(ui, g);
        let sep_kind = combo(ui, r, labels(SeparatorKind::ALL, SeparatorKind::label));
        let sep_text = ui.add(r, TextInput::new(), Layout::default().grow(1.0));
        caption(ui, g, "Words are");
        let case = combo(ui, g, labels(WordCase::ALL, WordCase::label));
        caption(ui, g, "Add digits");
        let add_digits = spin(ui, g, 0.0, 8.0);
        caption(ui, g, "Add symbols");
        let r = row(ui, g);
        let add_symbols = spin(ui, r, 0.0, 8.0);
        let symbols_words = combo(ui, r, labels(SymbolSet::ALL, SymbolSet::label));
        caption(ui, g, "Word list");
        let r = row(ui, g);
        let list = Field::add(ui, r, &word_list_ty(), "")?;

        let g = panel(Mode::Pattern);
        caption(ui, g, "Pattern");
        let pattern = ui.add(g, TextInput::new(), Layout::default().grow(1.0));
        ui.add(g, Label::new(""), Layout::default());
        let permute = ui.add(
            g,
            Checkbox::new("Shuffle the result", false),
            Layout::default(),
        );

        let g = panel(Mode::Pin);
        let pin = pair(
            ui,
            g,
            "Digits",
            (f64::from(PIN_MIN), f64::from(PIN_MAX)),
            f64::from(PIN_MAX),
        );
        ui.add(g, Label::new(""), Layout::default());
        let avoid = ui.add(
            g,
            Checkbox::new("Avoid obvious PINs", true),
            Layout::default(),
        );

        let g = panel(Mode::Pronounceable);
        caption(ui, g, "Groups");
        let groups = spin(ui, g, 1.0, 8.0);

        inputs.extend([
            length.slider.id(),
            length.spin.id(),
            symbols_chars.id(),
            custom.id(),
            custom_min.id(),
            exclude.id(),
            lookalike.id(),
            repeats.id(),
            words.slider.id(),
            words.spin.id(),
            sep_kind.id(),
            sep_text.id(),
            case.id(),
            add_digits.id(),
            add_symbols.id(),
            symbols_words.id(),
            pattern.id(),
            permute.id(),
            pin.slider.id(),
            pin.spin.id(),
            avoid.id(),
            groups.id(),
        ]);
        inputs.extend(uses.iter().map(|c| c.id()));
        inputs.extend(mins.iter().map(|c| c.id()));
        Some(Controls {
            output,
            meter,
            verdict,
            note,
            preset,
            save,
            delete,
            default,
            mode,
            panels,
            length,
            uses,
            mins,
            symbols_chars,
            custom,
            custom_min,
            exclude,
            lookalike,
            repeats,
            words,
            sep_kind,
            sep_text,
            case,
            add_digits,
            add_symbols,
            symbols_words,
            list,
            pattern,
            permute,
            pin,
            avoid,
            groups,
            inputs,
        })
    }

    fn pairs(&self) -> [&Pair; 3] {
        [&self.length, &self.words, &self.pin]
    }

    fn sync(&self, ui: &mut Ui, w: WidgetId) {
        for p in self.pairs() {
            if p.slider.id() == w {
                let v = ui.get(p.slider).map_or(0.0, Slider::value);
                ui.update(p.spin, |s| s.set_value(v));
            } else if p.spin.id() == w {
                let v = ui.get(p.spin).map_or(0.0, SpinBox::value);
                ui.update(p.slider, |s| s.set_value(v));
            }
        }
    }

    fn owns(&self, w: WidgetId) -> bool {
        self.inputs.contains(&w) || self.list.owns(w)
    }
}

impl State {
    fn read(&mut self, ui: &Ui, c: &Controls) {
        let r = &mut self.recipe;
        r.mode = Mode::ALL
            .get(ui.get(c.mode).map_or(0, RadioGroup::value))
            .copied()
            .unwrap_or(Mode::Characters);
        r.length = number(
            ui,
            if r.mode == Mode::Pin {
                c.pin.spin
            } else {
                c.length.spin
            },
        );
        let flags = [
            &mut r.use_lower,
            &mut r.use_upper,
            &mut r.use_digits,
            &mut r.use_symbols,
        ];
        for (flag, id) in flags.into_iter().zip(&c.uses) {
            *flag = checked(ui, *id);
        }
        let counts = [&mut r.lower, &mut r.upper, &mut r.digits, &mut r.symbols];
        for (count, id) in counts.into_iter().zip(&c.mins) {
            *count = number(ui, *id);
        }
        let symbols = if r.mode == Mode::Passphrase {
            c.symbols_words
        } else {
            c.symbols_chars
        };
        r.symbol_set = chosen(ui, symbols, SymbolSet::ALL).unwrap_or(SymbolSet::Common);
        r.custom = text(ui, c.custom);
        r.custom_min = number(ui, c.custom_min);
        r.exclude = text(ui, c.exclude);
        r.exclude_lookalike = checked(ui, c.lookalike);
        r.repeats = chosen(ui, c.repeats, Repeats::ALL).unwrap_or(Repeats::Allow);
        r.words = number(ui, c.words.spin);
        let kind = chosen(ui, c.sep_kind, SeparatorKind::ALL).unwrap_or(SeparatorKind::Text);
        r.separator = Separator::from_parts(kind, &text(ui, c.sep_text));
        r.case = chosen(ui, c.case, WordCase::ALL).unwrap_or(WordCase::Title);
        r.add_digits = number(ui, c.add_digits);
        r.add_symbols = number(ui, c.add_symbols);
        r.word_list = WordList::from_path(&c.list.value(ui).unwrap_or_default());
        r.pattern = text(ui, c.pattern);
        r.permute = checked(ui, c.permute);
        r.avoid_trivial_pin = checked(ui, c.avoid);
        r.groups = number(ui, c.groups);
    }

    fn show(&self, ui: &mut Ui, c: &Controls) {
        let r = &self.recipe;
        let length = f64::from(r.length);
        let pin = if (PIN_MIN..=PIN_MAX).contains(&r.length) {
            length
        } else {
            PIN_FALLBACK
        };
        for (p, v) in [
            (&c.length, length.max(4.0)),
            (&c.words, f64::from(r.words)),
            (&c.pin, pin),
        ] {
            ui.update(p.slider, |s| s.set_value(v));
            ui.update(p.spin, |s| s.set_value(v));
        }
        let flags = [r.use_lower, r.use_upper, r.use_digits, r.use_symbols];
        for (id, on) in c.uses.iter().zip(flags) {
            ui.update(*id, |w| w.set_value(on));
        }
        let counts = [r.lower, r.upper, r.digits, r.symbols];
        for (id, n) in c.mins.iter().zip(counts) {
            ui.update(*id, |w| w.set_value(f64::from(n)));
        }
        let symbols = Some(r.symbol_set.index());
        ui.update(c.symbols_chars, |w| w.set_value(symbols));
        ui.update(c.symbols_words, |w| w.set_value(symbols));
        ui.update(c.custom, |w| w.set_value(r.custom.clone()));
        ui.update(c.custom_min, |w| w.set_value(f64::from(r.custom_min)));
        ui.update(c.exclude, |w| w.set_value(r.exclude.clone()));
        ui.update(c.lookalike, |w| w.set_value(r.exclude_lookalike));
        let repeats = Some(r.repeats.index());
        ui.update(c.repeats, |w| w.set_value(repeats));
        let kind = Some(r.separator.kind().index());
        ui.update(c.sep_kind, |w| w.set_value(kind));
        ui.update(c.sep_text, |w| w.set_value(r.separator.text().to_string()));
        let case = Some(r.case.index());
        ui.update(c.case, |w| w.set_value(case));
        ui.update(c.add_digits, |w| w.set_value(f64::from(r.add_digits)));
        ui.update(c.add_symbols, |w| w.set_value(f64::from(r.add_symbols)));
        c.list.set(ui, &r.word_list.path_text());
        ui.update(c.pattern, |w| w.set_value(r.pattern.clone()));
        ui.update(c.permute, |w| w.set_value(r.permute));
        ui.update(c.avoid, |w| w.set_value(r.avoid_trivial_pin));
        ui.update(c.groups, |w| w.set_value(f64::from(r.groups)));
        let mode = r.mode.index();
        ui.update(c.mode, |w| w.set_value(mode));
        self.layout(ui, c);
    }

    fn layout(&self, ui: &mut Ui, c: &Controls) {
        let active = self.recipe.mode.index();
        for (i, panel) in c.panels.iter().enumerate() {
            ui.set_hidden(*panel, i != active);
        }
        let kind = chosen(ui, c.sep_kind, SeparatorKind::ALL);
        ui.set_disabled(c.sep_text, kind != Some(SeparatorKind::Text));
        ui.set_disabled(c.delete, self.presets.len() <= 1);
        let default = self.presets.get(self.current).is_some_and(|p| p.default);
        ui.update(c.default, |w| w.set_value(default));
        ui.set_disabled(c.default, default);
    }

    fn regenerate(&mut self, ui: &mut Ui, c: &Controls) {
        self.read(ui, c);
        self.layout(ui, c);
        let (output, level, value_text, note) = match generate::generate(&self.recipe) {
            Ok(g) => {
                self.bits = g.bits;
                let (level, rate) = rating(g.bits);
                let value_text = format!("{:.0} bits, {}", g.bits, rate.label());
                (
                    g.secret.expose().to_string(),
                    level,
                    value_text,
                    String::new(),
                )
            }
            Err(e) => {
                self.bits = 0.0;
                (String::new(), 0.0, "Unavailable".to_string(), e)
            }
        };
        ui.update(c.output, |t| t.set_value(output));
        ui.update(c.meter, |m| m.set_value(level));
        ui.update(c.verdict, |l| l.set_text(value_text));
        ui.set_hidden(c.note, note.is_empty());
        ui.update(c.note, |l| l.set_text(note));
    }

    fn choose(&mut self, ui: &mut Ui, c: &Controls) {
        let Some(i) = ui.get(c.preset).and_then(ComboBox::value) else {
            return;
        };
        let Some(p) = self.presets.get(i) else { return };
        self.current = i;
        self.recipe = p.recipe.clone();
        self.show(ui, c);
        self.regenerate(ui, c);
    }

    fn persist(&mut self, ui: &mut Ui, c: &Controls) {
        let names: Vec<String> = self.presets.iter().map(|p| p.name.clone()).collect();
        let current = Some(self.current);
        ui.update(c.preset, |w| {
            let a = w.set_items(names);
            let b = w.set_value(current);
            a || b
        });
        let stored = presets_to_value(&self.presets).and_then(|v| {
            self.component
                .set_value(PRESETS_KEY, v)
                .map_err(|e| format!("{e:#}"))
        });
        if let Err(e) = stored {
            ui.set_hidden(c.note, false);
            ui.update(c.note, |l| l.set_text(e));
        }
        self.layout(ui, c);
    }

    fn save_as(&mut self, ui: &mut Ui, c: &Controls, name: &str) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.read(ui, c);
        let recipe = self.recipe.clone();
        match self.presets.iter().position(|p| p.name == name) {
            Some(i) => {
                if let Some(p) = self.presets.get_mut(i) {
                    p.recipe = recipe;
                }
                self.current = i;
            }
            None => {
                self.presets.push(Preset {
                    name,
                    default: self.presets.is_empty(),
                    recipe,
                });
                self.current = self.presets.len() - 1;
            }
        }
        self.persist(ui, c);
    }

    fn delete(&mut self, ui: &mut Ui, c: &Controls) {
        if self.presets.len() <= 1 || self.current >= self.presets.len() {
            return;
        }
        let removed = self.presets.remove(self.current);
        if removed.default
            && let Some(first) = self.presets.first_mut()
        {
            first.default = true;
        }
        self.current = self.current.min(self.presets.len() - 1);
        self.persist(ui, c);
        self.choose(ui, c);
    }

    fn make_default(&mut self, ui: &mut Ui, c: &Controls) {
        for (i, p) in self.presets.iter_mut().enumerate() {
            p.default = i == self.current;
        }
        self.persist(ui, c);
    }

    fn name_prompt(&mut self, ui: &mut Ui) {
        let current = self
            .presets
            .get(self.current)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let spec = dialogs::prompt(
            "Save preset",
            "Name the preset. An existing name is replaced.",
            &current,
            "Save",
        );
        self.naming = Some(ui.open_dialog(spec));
    }
}

impl DialogLogic for Generator {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let Some(c) = Controls::build(ui, body, &self.state.presets) else {
            return;
        };
        let i = self.state.current;
        ui.update(c.preset, |w| w.set_value(Some(i)));
        self.state.show(ui, &c);
        self.state.regenerate(ui, &c);
        self.controls = Some(c);
        if self.history.ui.is_none() && self.history.shown {
            self.history.build(ui, body);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match self.history.event(ui, e) {
            LogicOut::Pass => {}
            other => return other,
        }
        let (Some(c), s) = (self.controls.as_ref(), &mut self.state) else {
            return LogicOut::Pass;
        };
        if let Some(changed) = c.list.handle(ui, e) {
            if changed {
                s.regenerate(ui, c);
            }
            return LogicOut::Handled;
        }
        match e {
            Event::DialogClosed(did, r) if s.naming == Some(*did) => {
                s.naming = None;
                if r.is(dialogs::OK) {
                    s.save_as(ui, c, r.text(dialogs::VALUE).unwrap_or_default());
                }
                LogicOut::Handled
            }
            Event::Clicked(w) if *w == c.save.id() => {
                s.name_prompt(ui);
                LogicOut::Handled
            }
            Event::Clicked(w) if *w == c.delete.id() => {
                s.delete(ui, c);
                LogicOut::Handled
            }
            Event::Toggled(w, _) if *w == c.default.id() => {
                s.make_default(ui, c);
                LogicOut::Handled
            }
            Event::SelectionChanged(w, _) if *w == c.preset.id() => {
                s.choose(ui, c);
                LogicOut::Handled
            }
            Event::SelectionChanged(w, _) | Event::Changed(w) | Event::Toggled(w, _)
                if *w == c.mode.id() || c.owns(*w) =>
            {
                c.sync(ui, *w);
                s.regenerate(ui, c);
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button == REGENERATE {
            if let Some(c) = self.controls.as_ref() {
                self.state.regenerate(ui, c);
            }
            return Finish::Stay;
        }
        let preset = self
            .state
            .presets
            .get(self.state.current)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let mut values = vec![
            (PRESET.to_string(), Value::Text(preset)),
            (BITS.to_string(), Value::Number(self.state.bits)),
        ];
        values.extend(self.history.values());
        Finish::Close(values)
    }
}

pub fn generator(
    component: Component,
    presets: Vec<Preset>,
    selected: usize,
    accept: &str,
    history: Option<Vec<genhistory::Item>>,
) -> DialogSpec {
    let current = selected.min(presets.len().saturating_sub(1));
    let recipe = presets
        .get(current)
        .map(|p| p.recipe.clone())
        .unwrap_or_default();
    let logic = Generator {
        state: State {
            component,
            presets,
            current,
            recipe,
            naming: None,
            bits: 0.0,
        },
        controls: None,
        history: History {
            shown: history.is_some(),
            open: false,
            items: history.unwrap_or_default(),
            ui: None,
            pick: None,
            clearing: None,
            cleared: false,
        },
    };
    let mut spec = DialogSpec::with_logic("Password generator", Box::new(logic))
        .width(DialogWidth::Wide)
        .button(DialogButton::new(
            dialogs::CANCEL,
            "Close",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(
            REGENERATE,
            "Generate again",
            ButtonRole::Secondary,
        ));
    if accept != "Copy" {
        spec = spec.button(DialogButton::new(COPY, "Copy", ButtonRole::Secondary));
    }
    spec.button(DialogButton::new(dialogs::OK, accept, ButtonRole::Primary))
}
