use super::*;

pub(super) const CMD_COMPLETE: &str = "file_dialog.complete";

pub(super) struct PathField(pub(super) TextInput);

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
