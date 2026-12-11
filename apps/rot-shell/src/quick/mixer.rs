use std::sync::mpsc;
use std::thread;

use rot_desktop::audio;
use rot_ui::Waker;

use crate::Msg;

enum Op {
    Volume(u32, f64),
    Mute(u32, bool),
    Default(u32),
}

impl Op {
    fn run(&self) -> Result<(), String> {
        match *self {
            Op::Volume(id, percent) => audio::set_volume(id, percent),
            Op::Mute(id, on) => audio::set_mute(id, on),
            Op::Default(id) => audio::set_default(id),
        }
    }

    fn same_slot(&self, other: &Op) -> bool {
        matches!((self, other), (Op::Volume(a, _), Op::Volume(b, _)) if a == b)
    }
}

pub struct Mixer {
    tx: mpsc::Sender<Op>,
}

impl Mixer {
    pub fn spawn(waker: Waker) -> Option<Mixer> {
        let (tx, rx) = mpsc::channel::<Op>();
        let spawned = thread::Builder::new()
            .name("rot-shell mixer".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut ops = vec![first];
                    ops.extend(rx.try_iter());
                    let mut kept: Vec<Op> = Vec::new();
                    for op in ops.into_iter().rev() {
                        if !kept.iter().any(|k| k.same_slot(&op)) {
                            kept.push(op);
                        }
                    }
                    for op in kept.into_iter().rev() {
                        if let Err(e) = op.run()
                            && !waker.send(Msg::QuickProblem(e))
                        {
                            return;
                        }
                    }
                }
            });
        match spawned {
            Ok(_) => Some(Mixer { tx }),
            Err(e) => {
                eprintln!("rot-shell: cannot start the mixer thread: {e}");
                None
            }
        }
    }

    pub fn volume(&self, id: u32, percent: f64) {
        let _ = self.tx.send(Op::Volume(id, percent));
    }

    pub fn mute(&self, id: u32, on: bool) {
        let _ = self.tx.send(Op::Mute(id, on));
    }

    pub fn default_sink(&self, id: u32) {
        let _ = self.tx.send(Op::Default(id));
    }
}
