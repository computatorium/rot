use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rot_base::Lru;

use crate::{Image, Waker};

const POOL: usize = 2;
const KEPT: usize = 2048;

type Make = dyn Fn(&Path) -> Option<Image> + Send + Sync;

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
    make: Arc<Make>,
    waker: RefCell<Option<Waker>>,
    slots: RefCell<Lru<u64, Slot>>,
    queue: Arc<Mutex<VecDeque<Job>>>,
    workers: Arc<AtomicUsize>,
}

impl Thumbs {
    pub fn new(make: impl Fn(&Path) -> Option<Image> + Send + Sync + 'static) -> Thumbs {
        Thumbs::bounded(KEPT, make)
    }

    pub fn bounded(
        kept: usize,
        make: impl Fn(&Path) -> Option<Image> + Send + Sync + 'static,
    ) -> Thumbs {
        Thumbs {
            make: Arc::new(make),
            waker: RefCell::new(None),
            slots: RefCell::new(Lru::new(kept)),
            queue: Arc::new(Mutex::new(VecDeque::new())),
            workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn set_waker(&self, w: Waker) {
        *self.waker.borrow_mut() = Some(w);
    }

    pub fn get(&self, key: u64, mtime: i64, path: &Path) -> Option<Image> {
        {
            let mut slots = self.slots.borrow_mut();
            match slots.get(&key) {
                Some(Slot::Pending(m)) if *m == mtime => return None,
                Some(Slot::Done(m, image)) if *m == mtime => return image.clone(),
                _ => {}
            }
        }
        self.waker.borrow().as_ref()?;
        let mut slots = self.slots.borrow_mut();
        slots.insert(key, Slot::Pending(mtime), 1);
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
            .insert(r.key, Slot::Done(r.mtime, r.image), 1);
    }

    pub fn clear(&self) {
        self.slots.borrow_mut().clear();
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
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
            let (queue, workers, reply, make) = (
                Arc::clone(&self.queue),
                Arc::clone(&self.workers),
                w.clone(),
                Arc::clone(&self.make),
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
