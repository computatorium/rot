use rot_ui::{
    Align, Ansi, Button, ButtonStyle, Canvas, Card, CardContent, Checkbox, ComboBox, Container,
    FormFill, Id, Justify, Label, Layout, List, LookOverride, Progress, Space, SpinBox, TextInput,
    TextRole, Tone, Ui, Widget, WidgetId, form_row,
};

use crate::engine::Env;
use crate::flow::Screen;

pub struct Locale {
    pub language: Id<ComboBox>,
    pub keyboard: Id<ComboBox>,
    pub zone: Id<ComboBox>,
}

pub struct Network {
    pub status: Id<Label>,
    pub list: Id<List>,
    pub password: Id<TextInput>,
    pub wifi: Vec<WidgetId>,
    pub connect: Id<Button>,
    pub refresh: Id<Button>,
}

#[derive(Clone, Copy)]
pub struct Disclosure {
    pub toggle: Id<Button>,
    pub scroll: Id<Container>,
    pub detail: Id<Label>,
}

#[derive(Clone, Copy)]
pub struct PlanView {
    pub summary: Id<Label>,
    pub warning: Id<Label>,
    pub more: Disclosure,
}

pub struct Kind {
    pub cards: Id<Container>,
}

pub struct Disk {
    pub cards: Id<Container>,
    pub plan: PlanView,
}

pub struct Storage {
    pub fs: Id<ComboBox>,
    pub swap: Id<ComboBox>,
    pub encrypt: Id<Checkbox>,
    pub tpm: Id<Checkbox>,
    pub secure_boot: Id<Checkbox>,
    pub advanced: Id<Button>,
    pub advanced_box: Id<Container>,
    pub size: Id<SpinBox>,
    pub size_auto: Id<Checkbox>,
    pub pass: Id<TextInput>,
    pub pass2: Id<TextInput>,
    pub keyboard: Id<Label>,
    pub size_rows: Vec<WidgetId>,
    pub pass_rows: Vec<WidgetId>,
}

pub struct User {
    pub full: Id<TextInput>,
    pub name: Id<TextInput>,
    pub host: Id<TextInput>,
    pub pass: Id<TextInput>,
    pub pass2: Id<TextInput>,
    pub keyboard: Id<Label>,
    pub admin: Id<Checkbox>,
    pub root: Id<TextInput>,
    pub root2: Id<TextInput>,
    pub root_rows: Vec<WidgetId>,
    pub updates: Id<Checkbox>,
}

pub struct Packages {
    pub hardware: Id<Label>,
    pub groups: Id<Container>,
    pub profile: Id<ComboBox>,
    pub desktop: Id<ComboBox>,
    pub multilib: Id<Checkbox>,
    pub summary: Id<Label>,
}

pub struct Review {
    pub status: Id<Label>,
    pub summary: Id<Container>,
    pub warning: Id<Label>,
    pub digest: Id<Label>,
    pub prompt: Id<Label>,
    pub confirm: Id<TextInput>,
    pub more: Disclosure,
}

pub struct Progression {
    pub bar: Id<Progress>,
    pub current: Id<Label>,
    pub log: Id<Label>,
    pub toggle: Id<Button>,
    pub more: Id<Container>,
    pub steps: Id<List>,
    pub output: Id<Label>,
}

pub struct Welcome {
    pub busy: Id<Progress>,
}

pub struct Widgets {
    pub canvas: Id<Canvas<Ansi>>,
    pub head: Id<Container>,
    pub title: Id<Label>,
    pub subtitle: Id<Label>,
    pub step: Id<Label>,
    pub error: Id<Label>,
    pub quit: Id<Button>,
    pub back: Id<Button>,
    pub next: Id<Button>,
    pub pages: Vec<(Screen, WidgetId)>,
    pub welcome: Welcome,
    pub locale: Locale,
    pub network: Network,
    pub kind: Kind,
    pub disk: Disk,
    pub storage: Storage,
    pub user: User,
    pub packages: Packages,
    pub review: Review,
    pub progress: Progression,
}

pub fn role(ui: &mut Ui, id: impl Into<WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(text),
            ..LookOverride::default()
        },
    );
}

pub fn text(ui: &mut Ui, parent: impl Into<WidgetId>, s: &str) -> Id<Label> {
    ui.add(parent, Label::new(s).wrap(true), Layout::default())
}

pub fn card(ui: &mut Ui, parent: impl Into<WidgetId>, content: CardContent) -> Id<Card> {
    ui.add(parent, Card::new(content), Layout::default())
}

pub fn muted(ui: &mut Ui, parent: impl Into<WidgetId>, s: &str) -> Id<Label> {
    ui.add(
        parent,
        Label::new(s).wrap(true).tone(Tone::Muted),
        Layout::default(),
    )
}

pub fn form(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::column().gap(Space::Lg).shrink(0.0),
    )
}

pub fn field<W: Widget>(ui: &mut Ui, form: Id<Container>, label: &str, w: W) -> (Id<W>, WidgetId) {
    let row = form_row(ui, form, FormFill::Control);
    ui.add(
        row.label,
        Label::new(label).tone(Tone::Muted).wrap(true),
        Layout::default(),
    );
    let c = ui.add(row.control, w, Layout::default().grow(1.0));
    (c, row.row.id())
}

pub fn disclosure(ui: &mut Ui, parent: Id<Container>) -> Disclosure {
    let m = ui.theme().metrics;
    let toggle = ui.add(
        parent,
        Button::new("Details").style(ButtonStyle::Compact),
        Layout::default().align_self(Align::Start),
    );
    let scroll = ui.add(
        parent,
        Container::new(),
        Layout::scroll().max_h(m.control_h * 6.0),
    );
    ui.set_hidden(scroll, true);
    let detail = ui.add(scroll, Label::new("").wrap(true), Layout::default());
    role(ui, detail, TextRole::Mono);
    Disclosure {
        toggle,
        scroll,
        detail,
    }
}

pub fn plan_view(ui: &mut Ui, parent: Id<Container>) -> PlanView {
    let summary = text(ui, parent, "");
    let warning = ui.add(
        parent,
        Label::new("").wrap(true).tone(Tone::Warning),
        Layout::default(),
    );
    let more = disclosure(ui, parent);
    PlanView {
        summary,
        warning,
        more,
    }
}

fn page(ui: &mut Ui, parent: Id<Container>, screen: Screen) -> (Id<Container>, (Screen, WidgetId)) {
    let p = ui.add(
        parent,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .gap(Space::Md)
            .grow(1.0),
    );
    ui.set_hidden(p, true);
    (p, (screen, p.id()))
}

fn index_of(items: &std::collections::BTreeSet<String>, want: &str) -> Option<usize> {
    items.iter().position(|i| i == want)
}

pub fn build(
    ui: &mut Ui,
    env: &Env,
    cfg: &rot_install::config::InstallConfig,
    animate: bool,
) -> Widgets {
    let m = ui.theme().metrics;
    let root = ui.root();
    ui.set_layout(root, Layout::overlay());
    let canvas = ui.add(root, Canvas::new(Ansi::new(animate)), Layout::default());
    let shell = ui.add(
        root,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .justify(Justify::Center)
            .pad(Space::Xl),
    );
    let panel = ui.add(
        shell,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Xl)
            .gap(Space::Lg)
            .max_w(m.dialog_wide + 2.0 * m.xl)
            .align_self(Align::Center),
    );
    let look = ui.theme().panel();
    ui.set_look(panel, look);
    let head = ui.add(
        panel,
        Container::new(),
        Layout::row().align(Align::Start).gap(Space::Md).shrink(0.0),
    );
    let heading = ui.add(
        head,
        Container::new(),
        Layout::column().gap(Space::Xs).grow(1.0),
    );
    let title = ui.add(heading, Label::new(""), Layout::default());
    role(ui, title, TextRole::Heading);
    let subtitle = ui.add(
        heading,
        Label::new("").wrap(true).tone(Tone::Muted),
        Layout::default(),
    );
    let step = ui.add(head, Label::new("").tone(Tone::Muted), Layout::default());
    role(ui, step, TextRole::Caption);
    let body = ui.add(
        panel,
        Container::new(),
        Layout::column().align(Align::Stretch).grow(1.0),
    );
    let error = ui.add(
        panel,
        Label::new("").wrap(true).tone(Tone::Urgent),
        Layout::default(),
    );
    let foot = ui.add(
        panel,
        Container::new(),
        Layout::row().gap(Space::Md).shrink(0.0),
    );
    let quit = ui.add(foot, Button::new("Quit"), Layout::default());
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let back = ui.add(foot, Button::new("Back"), Layout::default());
    let next = ui.add(
        foot,
        Button::new("Continue").style(ButtonStyle::Primary),
        Layout::default(),
    );
    role(ui, next, TextRole::Strong);

    let mut pages = Vec::new();
    let mut add = |ui: &mut Ui, s: Screen| {
        let (p, entry) = page(ui, body, s);
        pages.push(entry);
        p
    };

    let p = add(ui, Screen::Welcome);
    let centre = ui.add(
        p,
        Container::new(),
        Layout::column()
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(Space::Lg)
            .pad_xy(Space::Md, Space::Lg),
    );
    let hello = ui.add(
        centre,
        Label::new(Screen::Welcome.title()),
        Layout::default(),
    );
    role(ui, hello, TextRole::Title);
    ui.add(
        centre,
        Label::new(if env.firstboot {
            "Click Start to set up this system."
        } else {
            Screen::Welcome.subtitle()
        })
        .wrap(true)
        .tone(Tone::Muted),
        Layout::default().max_w(m.dialog_normal),
    );
    let busy = ui.add(
        centre,
        Progress::new().indeterminate(true),
        Layout::default().width(m.form_control_w),
    );
    let welcome = Welcome { busy };

    let p = add(ui, Screen::Locale);
    let g = form(ui, p);
    let language = field(
        ui,
        g,
        "Language",
        ComboBox::new(
            env.facts.locales.iter().cloned(),
            index_of(&env.facts.locales, &cfg.locale),
        ),
    )
    .0;
    let keyboard = field(
        ui,
        g,
        "Keyboard",
        ComboBox::new(
            env.facts.keymaps.iter().cloned(),
            index_of(&env.facts.keymaps, &cfg.keymap),
        ),
    )
    .0;
    let zone = field(
        ui,
        g,
        "Time zone",
        ComboBox::new(
            env.facts.timezones.iter().cloned(),
            index_of(&env.facts.timezones, &cfg.timezone),
        ),
    )
    .0;
    let locale = Locale {
        language,
        keyboard,
        zone,
    };

    let p = add(ui, Screen::Network);
    let status = text(ui, p, "");
    let list = ui.add(
        p,
        List::new(Vec::new()).focusable(true),
        Layout::default().grow(1.0),
    );
    let g = form(ui, p);
    let password = field(ui, g, "Password", TextInput::password()).0;
    let row = ui.add(p, Container::new(), Layout::row().gap(Space::Sm));
    let connect = ui.add(row, Button::new("Connect"), Layout::default());
    let refresh = ui.add(row, Button::new("Refresh"), Layout::default());
    let wifi: Vec<WidgetId> = vec![list.id(), g.id(), connect.id()];
    for id in &wifi {
        ui.set_hidden(*id, true);
    }
    let network = Network {
        status,
        list,
        password,
        wifi,
        connect,
        refresh,
    };

    let p = add(ui, Screen::Kind);
    let cards = ui.add(
        p,
        Container::new(),
        Layout::column().align(Align::Stretch).gap(Space::Md),
    );
    let kind = Kind { cards };

    let p = add(ui, Screen::Disk);
    let scroll = ui.add(p, Container::new(), Layout::scroll().grow(1.0));
    let cards = ui.add(
        scroll,
        Container::new(),
        Layout::column().align(Align::Stretch).gap(Space::Md),
    );
    let plan = plan_view(ui, p);
    let disk = Disk { cards, plan };

    let p = add(ui, Screen::Storage);
    let g = form(ui, p);
    let encrypt = ui.add(
        g,
        Checkbox::new("Encrypt this disk", false),
        Layout::default(),
    );
    let tpm = ui.add(
        g,
        Checkbox::new("Unlock automatically with this computer's TPM", false),
        Layout::default(),
    );
    let secure_boot = ui.add(
        g,
        Checkbox::new("Set up Secure Boot with Rot's own keys", false),
        Layout::default(),
    );
    let (pass, pass_a) = field(ui, g, "Passphrase", TextInput::password());
    let (pass2, pass_b) = field(ui, g, "Repeat passphrase", TextInput::password());
    let pass_keyboard = muted(ui, g, "");
    let (size_box, size_rows) = field(ui, g, "Space for Rot", Container::new());
    ui.set_layout(size_box, Layout::row().gap(Space::Sm));
    let size = ui.add(
        size_box,
        SpinBox::new(0.0, 0.0, 0.0)
            .step(1.0)
            .decimals(1)
            .suffix(" GiB"),
        Layout::default(),
    );
    let size_auto = ui.add(
        size_box,
        Checkbox::new("Automatic", true),
        Layout::default(),
    );
    ui.set_disabled(size, true);
    let advanced = ui.add(
        p,
        Button::new("Advanced").style(ButtonStyle::Compact),
        Layout::default().align_self(Align::Start),
    );
    let advanced_box = form(ui, p);
    ui.set_hidden(advanced_box, true);
    let fs = field(
        ui,
        advanced_box,
        "File system",
        ComboBox::new(
            crate::flow::storage::FILESYSTEMS.iter().map(|f| f.id()),
            Some(0),
        ),
    )
    .0;
    let swap = field(
        ui,
        advanced_box,
        "Swap",
        ComboBox::new(crate::flow::storage::SWAPS.iter().map(|s| s.0), Some(0)),
    )
    .0;
    let storage = Storage {
        fs,
        swap,
        encrypt,
        tpm,
        secure_boot,
        advanced,
        advanced_box,
        size,
        size_auto,
        pass,
        pass2,
        keyboard: pass_keyboard,
        size_rows: vec![size_rows],
        pass_rows: vec![pass_a, pass_b, pass_keyboard.id()],
    };

    let p = add(ui, Screen::User);
    let g = form(ui, p);
    let full = field(
        ui,
        g,
        "Full name",
        TextInput::new()
            .with_value(&cfg.user.full_name)
            .placeholder("Same as the username"),
    )
    .0;
    let name = field(
        ui,
        g,
        "Username",
        TextInput::new().with_value(&cfg.user.name),
    )
    .0;
    let host = field(
        ui,
        g,
        "Computer name",
        TextInput::new().with_value(&cfg.hostname),
    )
    .0;
    let upass = field(ui, g, "Password", TextInput::password()).0;
    let upass2 = field(ui, g, "Repeat password", TextInput::password()).0;
    let user_keyboard = muted(ui, g, "");
    let admin = ui.add(
        g,
        Checkbox::new("Make this account an administrator", cfg.user.admin),
        Layout::default(),
    );
    let (root, ra) = field(ui, g, "Administrator password", TextInput::password());
    let (root2, rb) = field(
        ui,
        g,
        "Repeat administrator password",
        TextInput::password(),
    );
    let root_rows: Vec<WidgetId> = vec![ra, rb];
    for id in &root_rows {
        ui.set_hidden(*id, cfg.user.admin);
    }
    let updates = ui.add(
        g,
        Checkbox::new("Check for updates automatically", cfg.update_check),
        Layout::default(),
    );
    muted(
        ui,
        p,
        "A username uses lowercase letters, digits, - and _, and starts with a letter.",
    );
    let user = User {
        full,
        name,
        host,
        pass: upass,
        pass2: upass2,
        keyboard: user_keyboard,
        admin,
        root,
        root2,
        root_rows,
        updates,
    };

    let pk = add(ui, Screen::Packages);
    let g = form(ui, pk);
    let profile = field(ui, g, "Profile", ComboBox::new(Vec::<String>::new(), None)).0;
    let desktop = field(ui, g, "Desktop", ComboBox::new(Vec::<String>::new(), None)).0;
    let multilib = ui.add(
        g,
        Checkbox::new("Include 32-bit support, needed for Steam and Wine", false),
        Layout::default(),
    );
    ui.set_hidden(
        multilib,
        env.facts.platform != Some(rot_core::boot::Platform::Pc),
    );
    let hardware = muted(ui, pk, "");
    let scroll = ui.add(pk, Container::new(), Layout::scroll().grow(1.0));
    let groups = ui.add(
        scroll,
        Container::new(),
        Layout::column().align(Align::Stretch).gap(Space::Lg),
    );
    let summary = muted(ui, pk, "");
    let packages = Packages {
        hardware,
        groups,
        profile,
        desktop,
        multilib,
        summary,
    };

    let p = add(ui, Screen::Review);
    let status = text(ui, p, "");
    let summary = form(ui, p);
    let warning = ui.add(
        p,
        Label::new("").wrap(true).tone(Tone::Warning),
        Layout::default(),
    );
    let digest = ui.add(
        p,
        Label::new("").tone(Tone::Muted),
        Layout::default().shrink(0.0),
    );
    role(ui, digest, TextRole::Mono);
    let prompt = text(ui, p, "");
    let confirm = ui.add(
        p,
        TextInput::new(),
        Layout::default().max_w(m.form_control_w).shrink(0.0),
    );
    let more = disclosure(ui, p);
    let review = Review {
        status,
        summary,
        warning,
        digest,
        prompt,
        confirm,
        more,
    };

    let p = add(ui, Screen::Progress);
    let bar = ui.add(p, Progress::new(), Layout::default());
    let current = text(ui, p, "");
    let log = ui.add(
        p,
        Label::new("").wrap(true).tone(Tone::Muted),
        Layout::default(),
    );
    ui.set_hidden(log, true);
    let toggle = ui.add(
        p,
        Button::new("Details").style(ButtonStyle::Compact),
        Layout::default().align_self(Align::Start),
    );
    let more = ui.add(
        p,
        Container::new(),
        Layout::column().align(Align::Stretch).gap(Space::Md),
    );
    ui.set_hidden(more, true);
    let steps = ui.add(
        more,
        List::new(Vec::new()).visible_rows(6),
        Layout::default(),
    );
    let output = ui.add(
        more,
        Label::new("").wrap(true).max_lines(8),
        Layout::default().min_h(m.control_h * 4.0),
    );
    role(ui, output, TextRole::Mono);
    let progress = Progression {
        bar,
        current,
        log,
        toggle,
        more,
        steps,
        output,
    };

    Widgets {
        canvas,
        head,
        title,
        subtitle,
        step,
        error,
        quit,
        back,
        next,
        pages,
        welcome,
        locale,
        network,
        kind,
        disk,
        storage,
        user,
        packages,
        review,
        progress,
    }
}
