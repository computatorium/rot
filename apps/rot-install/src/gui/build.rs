use rot_ui::{
    Align, Button, Canvas, Checkbox, ComboBox, Container, Edge, Id, Label, Layout, List,
    LookOverride, Progress, Space, TextInput, TextRole, Tone, Track, Ui, Widget, WidgetId,
};

use super::ansi::Ansi;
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
    pub connect: Id<Button>,
    pub refresh: Id<Button>,
}

pub struct Disk {
    pub list: Id<List>,
    pub detail: Id<Label>,
}

pub struct Storage {
    pub fs: Id<ComboBox>,
    pub swap: Id<ComboBox>,
    pub encrypt: Id<Checkbox>,
    pub size: Id<TextInput>,
    pub pass: Id<TextInput>,
    pub pass2: Id<TextInput>,
    pub size_rows: Vec<WidgetId>,
    pub pass_rows: Vec<WidgetId>,
    pub plan: Id<Label>,
}

pub struct User {
    pub full: Id<TextInput>,
    pub name: Id<TextInput>,
    pub host: Id<TextInput>,
    pub pass: Id<TextInput>,
    pub pass2: Id<TextInput>,
    pub admin: Id<Checkbox>,
    pub root: Id<TextInput>,
    pub root2: Id<TextInput>,
    pub root_rows: Vec<WidgetId>,
    pub updates: Id<Checkbox>,
}

pub struct Packages {
    pub groups: Id<Container>,
    pub profile: Id<ComboBox>,
    pub desktop: Id<ComboBox>,
    pub multilib: Id<Checkbox>,
    pub summary: Id<Label>,
}

pub struct Review {
    pub text: Id<Label>,
    pub digest: Id<Label>,
    pub prompt: Id<Label>,
    pub confirm: Id<TextInput>,
}

pub struct Progression {
    pub bar: Id<Progress>,
    pub current: Id<Label>,
    pub steps: Id<List>,
    pub output: Id<Label>,
}

pub struct Welcome {
    pub note: Id<Label>,
    pub busy: Id<Progress>,
}

pub struct Widgets {
    pub canvas: Id<Canvas<Ansi>>,
    pub title: Id<Label>,
    pub step: Id<Label>,
    pub error: Id<Label>,
    pub quit: Id<Button>,
    pub back: Id<Button>,
    pub next: Id<Button>,
    pub pages: Vec<(Screen, WidgetId)>,
    pub welcome: Welcome,
    pub locale: Locale,
    pub network: Network,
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

pub fn muted(ui: &mut Ui, parent: impl Into<WidgetId>, s: &str) -> Id<Label> {
    ui.add(
        parent,
        Label::new(s).wrap(true).tone(Tone::Muted),
        Layout::default(),
    )
}

pub fn grid(ui: &mut Ui, parent: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::grid_cols(&[Track::Auto, Track::Fr(1.0)]).gap(Space::Sm),
    )
}

pub fn field<W: Widget>(
    ui: &mut Ui,
    grid: Id<Container>,
    label: &str,
    w: W,
    max: f32,
) -> (Id<W>, [WidgetId; 2]) {
    let l = ui.add(grid, Label::new(label).tone(Tone::Muted), Layout::default());
    let c = ui.add(grid, w, Layout::default().grow(1.0).max_w(max));
    (c, [l.id(), c.id()])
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
        Layout::column().align(Align::Stretch).pad(Space::Xl),
    );
    let panel = ui.add(
        shell,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Lg)
            .gap(Space::Lg)
            .width(m.dialog_wide + 2.0 * m.lg)
            .grow(1.0)
            .align_self(Align::Center),
    );
    let colors = ui.theme().tokens.colors.clone();
    ui.set_look(
        panel,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(colors.separator),
            ..LookOverride::default()
        },
    );
    let head = ui.add(panel, Container::new(), Layout::row().gap(Space::Md));
    let title = ui.add(head, Label::new(""), Layout::default().grow(1.0));
    role(ui, title, TextRole::Heading);
    let step = ui.add(head, Label::new("").tone(Tone::Muted), Layout::default());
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
    let foot = ui.add(panel, Container::new(), Layout::row().gap(Space::Sm));
    let quit = ui.add(foot, Button::new("Quit"), Layout::default());
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let back = ui.add(foot, Button::new("Back"), Layout::default());
    let next = ui.add(foot, Button::new("Continue"), Layout::default());
    role(ui, next, TextRole::Strong);

    let mut pages = Vec::new();
    let mut add = |ui: &mut Ui, s: Screen| {
        let (p, entry) = page(ui, body, s);
        pages.push(entry);
        p
    };

    let p = add(ui, Screen::Welcome);
    let hello = ui.add(p, Label::new("Rot"), Layout::default());
    role(ui, hello, TextRole::Heading);
    text(
        ui,
        p,
        if env.firstboot {
            "This configures the system you just started: software, language, keyboard, time zone and your user. No disk is changed."
        } else {
            "This installs Rot: choose where, how the disk is set up, which software, your language and your user. Nothing is written before the review, where you confirm the exact plan."
        },
    );
    let note = muted(ui, p, "Reading the hardware and the disks…");
    let busy = ui.add(p, Progress::new().indeterminate(true), Layout::default());
    let welcome = Welcome { note, busy };

    let p = add(ui, Screen::Locale);
    let g = grid(ui, p);
    let language = field(
        ui,
        g,
        "Language",
        ComboBox::new(
            env.facts.locales.iter().cloned(),
            index_of(&env.facts.locales, &cfg.locale),
        ),
        m.form_control_w,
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
        m.form_control_w,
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
        m.form_control_w,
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
    let g = grid(ui, p);
    let password = field(ui, g, "Password", TextInput::password(), m.form_control_w).0;
    let row = ui.add(p, Container::new(), Layout::row().gap(Space::Sm));
    let connect = ui.add(row, Button::new("Connect"), Layout::default());
    let refresh = ui.add(row, Button::new("Refresh"), Layout::default());
    let network = Network {
        status,
        list,
        password,
        connect,
        refresh,
    };

    let p = add(ui, Screen::Disk);
    let list = ui.add(p, List::new(Vec::new()), Layout::default().grow(1.0));
    let detail = ui.add(
        p,
        Label::new("").wrap(true),
        Layout::default().min_h(m.control_h * 5.0),
    );
    let disk = Disk { list, detail };

    let p = add(ui, Screen::Storage);
    let g = grid(ui, p);
    let fs = field(
        ui,
        g,
        "File system",
        ComboBox::new(
            crate::flow::storage::FILESYSTEMS.iter().map(|f| f.id()),
            Some(0),
        ),
        m.form_control_w,
    )
    .0;
    let swap = field(
        ui,
        g,
        "Swap",
        ComboBox::new(crate::flow::storage::SWAPS.iter().map(|s| s.0), Some(0)),
        m.form_control_w,
    )
    .0;
    ui.add(g, Container::new(), Layout::default());
    let encrypt = ui.add(
        g,
        Checkbox::new("Encrypt the disk (LUKS2)", false),
        Layout::default(),
    );
    let (size, size_rows) = field(
        ui,
        g,
        "Size for Rot (GiB)",
        TextInput::new().placeholder("default"),
        m.form_control_w,
    );
    let (pass, pass_a) = field(ui, g, "Passphrase", TextInput::password(), m.form_control_w);
    let (pass2, pass_b) = field(
        ui,
        g,
        "Passphrase again",
        TextInput::password(),
        m.form_control_w,
    );
    let plan = text(ui, p, "");
    let storage = Storage {
        fs,
        swap,
        encrypt,
        size,
        pass,
        pass2,
        size_rows: size_rows.to_vec(),
        pass_rows: pass_a.into_iter().chain(pass_b).collect(),
        plan,
    };

    let p = add(ui, Screen::User);
    let g = grid(ui, p);
    let f = m.form_control_w;
    let full = field(
        ui,
        g,
        "Full name",
        TextInput::new().with_value(&cfg.user.full_name),
        f,
    )
    .0;
    let name = field(
        ui,
        g,
        "User name",
        TextInput::new().with_value(&cfg.user.name),
        f,
    )
    .0;
    let host = field(
        ui,
        g,
        "Computer name",
        TextInput::new().with_value(&cfg.hostname),
        f,
    )
    .0;
    let upass = field(ui, g, "Password", TextInput::password(), f).0;
    let upass2 = field(ui, g, "Password again", TextInput::password(), f).0;
    ui.add(g, Container::new(), Layout::default());
    let admin = ui.add(
        g,
        Checkbox::new("Administrator (sudo); root is locked", cfg.user.admin),
        Layout::default(),
    );
    let (root, ra) = field(ui, g, "Root password", TextInput::password(), f);
    let (root2, rb) = field(ui, g, "Root password again", TextInput::password(), f);
    ui.add(g, Container::new(), Layout::default());
    let updates = ui.add(
        g,
        Checkbox::new(
            "Check for updates daily, in the background",
            cfg.update_check,
        ),
        Layout::default(),
    );
    muted(
        ui,
        p,
        "User names: lowercase letters, digits, '-' and '_', starting with a letter.",
    );
    let user = User {
        full,
        name,
        host,
        pass: upass,
        pass2: upass2,
        admin,
        root,
        root2,
        root_rows: ra.into_iter().chain(rb).collect(),
        updates,
    };

    let pk = add(ui, Screen::Packages);
    let g = grid(ui, pk);
    let profile = field(
        ui,
        g,
        "Profile",
        ComboBox::new(Vec::<String>::new(), None),
        f,
    )
    .0;
    let desktop = field(
        ui,
        g,
        "Desktop",
        ComboBox::new(Vec::<String>::new(), None),
        f,
    )
    .0;
    ui.add(g, Container::new(), Layout::default());
    let multilib = ui.add(
        g,
        Checkbox::new("32-bit libraries (multilib; Steam, Wine)", false),
        Layout::default(),
    );
    ui.set_hidden(multilib, env.facts.platform != "pc");
    let summary = text(ui, pk, "");
    let scroll = ui.add(pk, Container::new(), Layout::scroll().grow(1.0));
    let groups = ui.add(
        scroll,
        Container::new(),
        Layout::column().align(Align::Stretch).gap(Space::Xs),
    );
    let packages = Packages {
        groups,
        profile,
        desktop,
        multilib,
        summary,
    };

    let p = add(ui, Screen::Review);
    let scroll = ui.add(p, Container::new(), Layout::scroll().grow(1.0));
    let rtext = ui.add(scroll, Label::new("").wrap(true), Layout::default());
    let digest = ui.add(p, Label::new(""), Layout::default());
    role(ui, digest, TextRole::Mono);
    let prompt = text(ui, p, "");
    let confirm = ui.add(
        p,
        TextInput::new(),
        Layout::default().max_w(m.form_control_w),
    );
    let review = Review {
        text: rtext,
        digest,
        prompt,
        confirm,
    };

    let p = add(ui, Screen::Progress);
    let bar = ui.add(p, Progress::new(), Layout::default());
    let current = text(ui, p, "");
    let steps = ui.add(p, List::new(Vec::new()), Layout::default().grow(1.0));
    let output = ui.add(
        p,
        Label::new("").wrap(true).max_lines(8),
        Layout::default().min_h(m.control_h * 4.0),
    );
    role(ui, output, TextRole::Mono);
    let progress = Progression {
        bar,
        current,
        steps,
        output,
    };

    Widgets {
        canvas,
        title,
        step,
        error,
        quit,
        back,
        next,
        pages,
        welcome,
        locale,
        network,
        disk,
        storage,
        user,
        packages,
        review,
        progress,
    }
}
