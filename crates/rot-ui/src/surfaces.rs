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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputId(u32);

impl OutputId {
    pub(crate) fn new(raw: u32) -> OutputId {
        OutputId(raw)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub id: OutputId,

    pub name: Option<String>,
    pub description: Option<String>,

    pub scale: i32,

    pub logical_size: Option<(i32, i32)>,
}

impl OutputInfo {
    pub fn key(&self) -> Option<&str> {
        self.name.as_deref().or(self.description.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    Added(OutputInfo),
    Changed(OutputInfo),
    Removed(OutputId),
}

#[derive(Default)]
pub(crate) struct Registry {
    surfaces: Vec<(SurfaceId, Option<OutputId>)>,
    outputs: Vec<OutputInfo>,
}

impl Registry {
    pub fn add_surface(&mut self, id: SurfaceId, output: Option<OutputId>) {
        self.surfaces.push((id, output));
    }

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
