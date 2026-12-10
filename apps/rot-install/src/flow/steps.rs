use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use rot_sys::cancel::CancelToken;

use crate::engine::{self, Env, Prepared, Progress, Secrets};

const OUTPUT_LINES: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Planned,
    Running,
    Ok,
    Failed,
}

pub struct Row {
    pub phase: String,
    pub index: u64,
    pub label: String,
    pub status: Status,
}

#[derive(Default)]
pub struct Steps {
    pub rows: Vec<Row>,
    pub planned: usize,
    pub output: VecDeque<String>,
    pub rows_rev: u64,
    pub output_rev: u64,
    pub failure: Option<String>,
    pub done: Option<Result<String, String>>,
}

pub struct Run {
    pub rx: Receiver<Progress>,
    pub cancel: CancelToken,
}

pub fn launch(env: Arc<Env>, p: Prepared, secrets: Secrets) -> Run {
    let (tx, rx) = channel();
    let cancel = CancelToken::new();
    let token = cancel.clone();
    let digest = p.digest.clone();
    std::thread::spawn(move || engine::run(&env, &p, &digest, secrets, token, tx));
    Run { rx, cancel }
}

impl Steps {
    pub fn ingest(&mut self, p: Progress) {
        match p {
            Progress::Event(v) => self.event(&v),
            Progress::Finished(r) => self.done = Some(r),
        }
    }

    fn event(&mut self, v: &serde_json::Value) {
        let st = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let event = v.get("event").and_then(|x| x.as_str());
        let phase = st("phase");
        let index = v.get("index").and_then(|x| x.as_u64()).unwrap_or(0);
        match event {
            Some("dry-run") | Some("step-start") => {
                self.rows_rev += 1;
                self.rows.push(Row {
                    phase,
                    index,
                    label: st("label"),
                    status: if event == Some("dry-run") {
                        Status::Planned
                    } else {
                        Status::Running
                    },
                })
            }
            Some("planned") => self.planned += 1,
            Some("step-ok") => self.mark(&phase, index, Status::Ok),
            Some("step-failed") => {
                self.mark(&phase, index, Status::Failed);
                self.failure = Some(format!(
                    "{} failed: {}\n\nRecovery: {}",
                    st("label"),
                    st("detail"),
                    st("recovery")
                ));
            }
            Some("refused") => self.failure = Some(st("reason")),
            Some("output") => {
                self.output_rev += 1;
                self.output.push_back(st("line"));
                while self.output.len() > OUTPUT_LINES {
                    self.output.pop_front();
                }
            }
            _ => {}
        }
    }

    fn mark(&mut self, phase: &str, index: u64, status: Status) {
        self.rows_rev += 1;
        if let Some(r) = self
            .rows
            .iter_mut()
            .rev()
            .find(|r| r.phase == phase && r.index == index)
        {
            r.status = status;
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.planned == 0 {
            return 0.0;
        }
        (self.finished() as f32 / self.planned as f32).clamp(0.0, 1.0)
    }

    pub fn finished(&self) -> usize {
        self.rows.iter().filter(|r| r.status == Status::Ok).count()
    }

    pub fn current(&self) -> Option<&Row> {
        self.rows.iter().rev().find(|r| r.status == Status::Running)
    }
}
