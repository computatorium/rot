//! Handles and bookkeeping for the surfaces an app opens and the outputs
//! the compositor offers. Pure data: the platform layer feeds it and the
//! app reads it through [`crate::Host`].

/// A top-level surface (window or layer surface) opened through
/// [`crate::Host::open`]. Popups and dialogs have no handle: they belong to
/// the surface that opened them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceId(u32);

impl SurfaceId {
    pub(crate) fn new(raw: u32) -> SurfaceId {
        SurfaceId(raw)
    }

    pub(crate) fn raw(self) -> u32 {
        self.0
    }
}

/// A compositor output (`wl_output`). Stable while the output exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputId(u32);

impl OutputId {
    pub(crate) fn new(raw: u32) -> OutputId {
        OutputId(raw)
    }
}

/// What the app knows about an output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub id: OutputId,
    /// `DP-1`, `eDP-1`, … when the compositor reports it.
    pub name: Option<String>,
    pub description: Option<String>,
    /// The integer scale factor.
    pub scale: i32,
    /// Logical size, when known.
    pub logical_size: Option<(i32, i32)>,
}

impl OutputInfo {
    /// A name the app can use to match this output against other sources
    /// (the name, else the description).
    pub fn key(&self) -> Option<&str> {
        self.name.as_deref().or(self.description.as_deref())
    }
}

/// An output appeared, changed or went away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    Added(OutputInfo),
    Changed(OutputInfo),
    Removed(OutputId),
}

/// Which surfaces are open and on which output, and which outputs exist.
#[derive(Default)]
pub(crate) struct Registry {
    surfaces: Vec<(SurfaceId, Option<OutputId>)>,
    outputs: Vec<OutputInfo>,
}

impl Registry {
    pub fn add_surface(&mut self, id: SurfaceId, output: Option<OutputId>) {
        self.surfaces.push((id, output));
    }

    /// True if the surface was registered.
    pub fn remove_surface(&mut self, id: SurfaceId) -> bool {
        let n = self.surfaces.len();
        self.surfaces.retain(|(s, _)| *s != id);
        self.surfaces.len() != n
    }

    pub fn contains(&self, id: SurfaceId) -> bool {
        self.surfaces.iter().any(|(s, _)| *s == id)
    }

    pub fn surfaces(&self) -> Vec<SurfaceId> {
        self.surfaces.iter().map(|(s, _)| *s).collect()
    }

    pub fn output_of(&self, id: SurfaceId) -> Option<OutputId> {
        self.surfaces.iter().find(|(s, _)| *s == id)?.1
    }

    /// The surfaces opened on `output`.
    pub fn on_output(&self, output: OutputId) -> Vec<SurfaceId> {
        self.surfaces
            .iter()
            .filter(|(_, o)| *o == Some(output))
            .map(|(s, _)| *s)
            .collect()
    }

    pub fn outputs(&self) -> &[OutputInfo] {
        &self.outputs
    }

    pub fn output(&self, id: OutputId) -> Option<&OutputInfo> {
        self.outputs.iter().find(|o| o.id == id)
    }

    /// Record an output; true if it is new.
    pub fn upsert_output(&mut self, info: OutputInfo) -> bool {
        match self.outputs.iter_mut().find(|o| o.id == info.id) {
            Some(o) => {
                *o = info;
                false
            }
            None => {
                self.outputs.push(info);
                true
            }
        }
    }

    /// Forget an output; its surfaces lose the association and are
    /// returned (the compositor closes them, the app is told then).
    pub fn remove_output(&mut self, id: OutputId) -> Vec<SurfaceId> {
        self.outputs.retain(|o| o.id != id);
        let mut orphaned = Vec::new();
        for (s, o) in &mut self.surfaces {
            if *o == Some(id) {
                *o = None;
                orphaned.push(*s);
            }
        }
        orphaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(n: u32, name: &str) -> OutputInfo {
        OutputInfo {
            id: OutputId::new(n),
            name: Some(name.into()),
            description: None,
            scale: 1,
            logical_size: Some((1920, 1080)),
        }
    }

    #[test]
    fn surfaces_register_and_unregister_in_order() {
        let mut r = Registry::default();
        let (a, b) = (SurfaceId::new(1), SurfaceId::new(5));
        r.add_surface(a, None);
        r.add_surface(b, Some(OutputId::new(2)));
        assert_eq!(r.surfaces(), vec![a, b]);
        assert!(r.contains(b));
        assert!(r.remove_surface(a));
        assert!(!r.remove_surface(a));
        assert_eq!(r.surfaces(), vec![b]);
        assert_eq!(r.output_of(b), Some(OutputId::new(2)));
        assert_eq!(r.output_of(a), None);
    }

    #[test]
    fn outputs_are_new_once_and_updated_in_place() {
        let mut r = Registry::default();
        assert!(r.upsert_output(out(2, "DP-1")));
        assert!(!r.upsert_output(out(2, "DP-9")));
        assert!(r.upsert_output(out(3, "HDMI-A-1")));
        assert_eq!(r.outputs().len(), 2);
        assert_eq!(r.output(OutputId::new(2)).unwrap().key(), Some("DP-9"));
    }

    #[test]
    fn one_surface_per_output_follows_output_removal() {
        let mut r = Registry::default();
        r.upsert_output(out(2, "DP-1"));
        r.upsert_output(out(3, "DP-2"));
        let (bar1, bar2, notes) = (SurfaceId::new(10), SurfaceId::new(11), SurfaceId::new(12));
        r.add_surface(bar1, Some(OutputId::new(2)));
        r.add_surface(bar2, Some(OutputId::new(3)));
        r.add_surface(notes, None);
        assert_eq!(r.on_output(OutputId::new(3)), vec![bar2]);
        assert_eq!(r.remove_output(OutputId::new(3)), vec![bar2]);
        assert_eq!(r.outputs().len(), 1);
        assert!(r.on_output(OutputId::new(3)).is_empty());
        assert_eq!(r.on_output(OutputId::new(2)), vec![bar1]);
        // A surface of an unknown output stays registered until closed.
        assert!(r.contains(bar2));
        assert!(r.remove_output(OutputId::new(99)).is_empty());
    }

    #[test]
    fn output_key_falls_back_to_the_description() {
        let mut o = out(1, "x");
        o.name = None;
        assert_eq!(o.key(), None);
        o.description = Some("Acme 24\"".into());
        assert_eq!(o.key(), Some("Acme 24\""));
    }
}
