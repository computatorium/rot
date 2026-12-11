use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use rot_core::config::LayerTexts;
use rot_ui::{
    Anchor, BUTTON_LEFT, Cx, Event, Extent, Host, Id, Input, Key, KeyPress, KeyboardMode, Layer,
    LayerSpec, Layout, Message, MultiApp, OutputEvent, PaintCx, PxRect, SurfaceId, TextRole,
    Tokens, Ui, Waker, Widget, WindowSpec,
};

const SECOND: Duration = Duration::from_secs(1);
const SIDE_ROWS: f32 = 3.0;

struct Tick;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Counting,
    Done,
    Cancelled,
}

struct Face {
    left: Rc<Cell<u32>>,
}

impl Widget for Face {
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let colors = cx.theme.tokens.colors.clone();
        let line = cx.line(cx.theme.metrics.border).max(1);
        let r: PxRect = cx.px;
        cx.painter.fill(r, colors.surface);
        cx.painter.frame(r, line, colors.separator);
        let s = cx.scale;
        let style = cx.theme.role_style(TextRole::Heading).clone();
        let text = self.left.get().to_string();
        let l = cx.text.layout(&text, &style, None, s);
        let tw = rot_base::px(l.width(), s);
        let th = rot_base::px(l.height(), s);
        let x = r.x0 + (r.w() - tw) / 2;
        let y = r.y0 + (r.h() - th) / 2;
        cx.painter
            .text(cx.text, &l, x as f32, y as f32, colors.text);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Press {
            button: BUTTON_LEFT,
            ..
        } = ev
        {
            cx.emit(Event::Cancel);
            return true;
        }
        false
    }

    fn claims_press(&self, _button: u32) -> bool {
        true
    }
}

struct Countdown {
    tokens: Tokens,
    screen: Option<String>,
    left: Rc<Cell<u32>>,
    surface: Option<(SurfaceId, Id<Face>)>,
    waker: Option<Waker>,
    state: Rc<Cell<State>>,
}

impl Countdown {
    fn open(&mut self, host: &mut Host<'_>, info: &rot_ui::OutputInfo) {
        if self.surface.is_some() {
            return;
        }
        if let Some(want) = &self.screen
            && info.name.as_deref() != Some(want.as_str())
        {
            return;
        }
        let mut ui = Ui::new(&self.tokens);
        let side = ui.theme().metrics.control_h * SIDE_ROWS;
        let side = u32::try_from(rot_base::px(side, 1.0)).unwrap_or(0);
        let root = ui.root();
        let face = ui.add(
            root,
            Face {
                left: self.left.clone(),
            },
            Layout::column().grow(1.0),
        );
        let spec = WindowSpec::layer(
            "Recording starts",
            LayerSpec {
                namespace: "rot-capture-countdown".into(),
                layer: Layer::Overlay,
                anchor: Anchor::default(),
                width: Extent::Px(side),
                height: Extent::Px(side),
                margin_top: Extent::Px(0),
                margin_right: 0,
                margin_bottom: 0,
                margin_left: 0,
                keyboard: KeyboardMode::OnDemand,
                exclusive_zone: 0,
                opaque: true,
            },
        );
        match host.open(spec, Some(info.id), ui) {
            Ok(id) => self.surface = Some((id, face)),
            Err(e) => eprintln!("rot-capture: cannot show the countdown: {e:#}"),
        }
    }

    fn end(&mut self, host: &mut Host<'_>, state: State) {
        self.state.set(state);
        if let Some((id, _)) = self.surface.take() {
            host.close(id);
        }
        host.quit();
    }
}

impl MultiApp for Countdown {
    fn start(&mut self, _host: &mut Host<'_>, waker: Waker) {
        waker.send_after(SECOND, Tick);
        self.waker = Some(waker);
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        if let OutputEvent::Added(info) = ev {
            self.open(host, &info);
        }
    }

    fn key(&mut self, host: &mut Host<'_>, _surface: SurfaceId, k: &KeyPress) -> bool {
        if k.key == Key::Escape {
            self.end(host, State::Cancelled);
            return true;
        }
        false
    }

    fn event(&mut self, host: &mut Host<'_>, _surface: SurfaceId, e: Event) {
        if matches!(e, Event::Cancel | Event::CloseRequested) {
            self.end(host, State::Cancelled);
        }
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        if msg.downcast::<Tick>().is_err() {
            return;
        }
        let left = self.left.get().saturating_sub(1);
        self.left.set(left);
        if left == 0 {
            self.end(host, State::Done);
            return;
        }
        if let Some((id, _)) = self.surface
            && let Some(ui) = host.ui(id)
        {
            ui.damage_all();
        }
        if let Some(w) = &self.waker {
            w.send_after(SECOND, Tick);
        }
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, _surface: SurfaceId) {
        if self.state.get() == State::Counting {
            self.end(host, State::Cancelled);
        }
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        if let Some((id, _)) = self.surface
            && let Some(ui) = host.ui(id)
        {
            ui.set_tokens(tokens);
        }
    }

    fn config_changed(&mut self, _host: &mut Host<'_>, _text: LayerTexts) {}
}

pub fn run(seconds: u32, screen: Option<String>) -> Result<bool> {
    rot_ui::check_display()?;
    let read =
        rot_ui::standard::Config::<crate::config::Config>::start(crate::config::SCHEMA, &[])?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let own = tokens.clone();
    let state = Rc::new(Cell::new(State::Counting));
    let seen = state.clone();
    rot_ui::run_multi(
        "Capture",
        "org.rot.Capture",
        &tokens,
        read,
        move |_loaded, _component| Countdown {
            tokens: own,
            screen,
            left: Rc::new(Cell::new(seconds)),
            surface: None,
            waker: None,
            state: seen,
        },
    )?;
    Ok(state.get() == State::Done)
}
