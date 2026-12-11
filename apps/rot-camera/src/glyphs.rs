use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use rot_ui::{Painter, PixelOrder, Rgba, TextStyle, TextSystem};

use crate::filters::{Atlas, Glyphs};

const RAMP: &str = " .:-=+*#%@";
const CACHED: usize = 8;
const LINE_FILL: f32 = 0.85;

struct Request {
    cell_h: usize,
    reply: Sender<Option<Arc<Atlas>>>,
}

pub struct Typeface {
    requests: Mutex<Sender<Request>>,
}

impl Typeface {
    pub fn new(style: TextStyle, ink: Rgba) -> Typeface {
        let (tx, rx) = mpsc::channel::<Request>();
        let _ = std::thread::Builder::new()
            .name("camera-glyphs".into())
            .spawn(move || {
                let mut system: Option<TextSystem> = None;
                let mut cache: Vec<(usize, Arc<Atlas>)> = Vec::new();
                while let Ok(req) = rx.recv() {
                    let hit = cache.iter().find(|(h, _)| *h == req.cell_h);
                    let atlas = match hit {
                        Some((_, a)) => Some(a.clone()),
                        None => {
                            let sys = system.get_or_insert_with(TextSystem::new);
                            let built = build(sys, &style, ink, req.cell_h).map(Arc::new);
                            if let Some(a) = &built {
                                cache.push((req.cell_h, a.clone()));
                                if cache.len() > CACHED {
                                    cache.remove(0);
                                }
                            }
                            built
                        }
                    };
                    let _ = req.reply.send(atlas);
                }
            });
        Typeface {
            requests: Mutex::new(tx),
        }
    }
}

fn build(system: &mut TextSystem, base: &TextStyle, ink: Rgba, cell_h: usize) -> Option<Atlas> {
    let mut style = base.clone();
    style.size = (cell_h as f32 * LINE_FILL).max(4.0);
    let probe = system.layout("M", &style, None, 1.0);
    let cell_w = probe.width().ceil().max(1.0) as usize;
    let cell_h = probe.height().ceil().max(1.0) as usize;
    let count = RAMP.chars().count();
    let mut coverage = Vec::with_capacity(count * cell_w * cell_h);
    for ch in RAMP.chars() {
        let layout = system.layout(&ch.to_string(), &style, None, 1.0);
        let mut cell = vec![0u8; cell_w * cell_h * 4];
        let mut painter = Painter::new(&mut cell, cell_w as u32, cell_h as u32, PixelOrder::Rgba);
        painter.text(system, &layout, 0.0, 0.0, ink);
        coverage.extend(cell.as_chunks::<4>().0.iter().map(|p| p[3]));
    }
    Some(Atlas {
        cell_w,
        cell_h,
        coverage,
        count,
    })
}

impl Glyphs for Typeface {
    fn atlas(&self, cell_h: usize) -> Option<Arc<Atlas>> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .lock()
            .ok()?
            .send(Request { cell_h, reply })
            .ok()?;
        answer.recv().ok().flatten()
    }
}
