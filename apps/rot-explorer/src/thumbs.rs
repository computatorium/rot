use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rot_desktop::thumbs::{self, Size};
use rot_ui::{Image, Waker};

const POOL: usize = 2;
const KEPT: usize = 2048;
const CLASS: Size = Size::Normal;

pub struct Ready {
    pub key: u64,
    pub mtime: i64,
    pub image: Option<Image>,
}

struct Job {
    key: u64,
    mtime: i64,
    path: PathBuf,
}

enum Slot {
    Pending(i64),
    Done(i64, Option<Image>),
}

pub struct Thumbs {
    waker: RefCell<Option<Waker>>,
    slots: RefCell<HashMap<u64, Slot>>,
    queue: Arc<Mutex<VecDeque<Job>>>,
    workers: Arc<AtomicUsize>,
}

impl Thumbs {
    pub fn new() -> Thumbs {
        Thumbs {
            waker: RefCell::new(None),
            slots: RefCell::new(HashMap::new()),
            queue: Arc::new(Mutex::new(VecDeque::new())),
            workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn set_waker(&self, w: Waker) {
        *self.waker.borrow_mut() = Some(w);
    }

    pub fn wanted(mime: &str) -> bool {
        mime.starts_with("image/")
    }

    pub fn get(&self, key: u64, mtime: i64, path: &Path) -> Option<Image> {
        {
            let slots = self.slots.borrow();
            match slots.get(&key) {
                Some(Slot::Pending(m)) if *m == mtime => return None,
                Some(Slot::Done(m, image)) if *m == mtime => return image.clone(),
                _ => {}
            }
        }
        self.waker.borrow().as_ref()?;
        let mut slots = self.slots.borrow_mut();
        if slots.len() >= KEPT {
            slots.retain(|_, s| matches!(s, Slot::Pending(_)));
        }
        slots.insert(key, Slot::Pending(mtime));
        drop(slots);
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(Job {
                key,
                mtime,
                path: path.to_path_buf(),
            });
        }
        self.pump();
        None
    }

    pub fn store(&self, r: Ready) {
        self.slots
            .borrow_mut()
            .insert(r.key, Slot::Done(r.mtime, r.image));
    }

    fn pump(&self) {
        let Some(w) = self.waker.borrow().clone() else {
            return;
        };
        while self.workers.load(Ordering::SeqCst) < POOL {
            let queued = self.queue.lock().map_or(0, |q| q.len());
            if queued == 0 {
                break;
            }
            self.workers.fetch_add(1, Ordering::SeqCst);
            let (queue, workers, reply) = (
                Arc::clone(&self.queue),
                Arc::clone(&self.workers),
                w.clone(),
            );
            let started = w.spawn_job("thumbs", move || {
                loop {
                    let job = match queue.lock() {
                        Ok(mut q) => {
                            let j = q.pop_front();
                            if j.is_none() {
                                workers.fetch_sub(1, Ordering::SeqCst);
                            }
                            j
                        }
                        Err(_) => {
                            workers.fetch_sub(1, Ordering::SeqCst);
                            None
                        }
                    };
                    let Some(job) = job else { break };
                    reply.send(Ready {
                        key: job.key,
                        mtime: job.mtime,
                        image: make(&job.path),
                    });
                }
            });
            if started.is_err() {
                self.workers.fetch_sub(1, Ordering::SeqCst);
                break;
            }
        }
    }
}

fn make(path: &Path) -> Option<Image> {
    if thumbs::failed(path) {
        return None;
    }
    if let Some(img) = thumbs::lookup(path, CLASS).and_then(|c| Image::load(&c, CLASS.px()).ok()) {
        return Some(img);
    }
    match rot_codec::thumbnail(path, CLASS.px()) {
        Ok(f) => {
            let _ = thumbs::store(path, CLASS, f.w, f.h, &f.rgba);
            Image::from_rgba(f.w, f.h, f.rgba).ok()
        }
        Err(_) => {
            let _ = thumbs::fail(path);
            None
        }
    }
}
