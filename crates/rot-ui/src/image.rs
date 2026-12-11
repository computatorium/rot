use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, bail};
use rot_base::Lru;
use rot_base::stats::{self, Stat};

pub const IMAGE_BUDGET: usize = 16 << 20;

pub const SCALED_BUDGET: usize = 8 << 20;

const QUEUE_LEN: usize = 256;

const MAX_NAMES: usize = 4096;

const ENTRY_OVERHEAD: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image(Arc<ImageData>);

#[derive(Debug)]
struct ImageData {
    id: u64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    symbolic: bool,
}

impl PartialEq for ImageData {
    fn eq(&self, o: &ImageData) -> bool {
        (self.width, self.height) == (o.width, o.height) && self.rgba == o.rgba
    }
}
impl Eq for ImageData {}

fn next_image_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Image {
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Image> {
        if rgba.len() != width as usize * height as usize * 4 {
            bail!("image data does not match {width}×{height}");
        }
        for p in rgba.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 127) / 255) as u8;
            }
        }
        Ok(Image(Arc::new(ImageData {
            id: next_image_id(),
            width,
            height,
            rgba,
            symbolic: false,
        })))
    }

    pub(crate) fn from_premultiplied(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        (width > 0 && height > 0 && rgba.len() == width as usize * height as usize * 4).then(|| {
            Image(Arc::new(ImageData {
                id: next_image_id(),
                width,
                height,
                rgba,
                symbolic: false,
            }))
        })
    }

    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut out = self.0.rgba.clone();
        for p in out.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        out
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    pub fn symbolic(&self) -> bool {
        self.0.symbolic
    }

    pub fn data(&self) -> &[u8] {
        &self.0.rgba
    }

    pub fn from_png(bytes: &[u8]) -> Result<Image> {
        Image::from_decoded(rot_codec::decode_still(bytes, "png", u64::MAX)?)
    }

    pub fn from_svg(bytes: &[u8], size: u32) -> Result<Image> {
        let f = rot_codec::rasterize_svg(bytes, size)?;
        Image::from_rgba(f.w, f.h, f.rgba)
    }

    pub fn load(path: &Path, size: u32) -> Result<Image> {
        let bytes = rot_sys::fsutil::read_bytes_capped(path, IMAGE_FILE_MAX)
            .with_context(|| format!("reading {}", path.display()))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let r = if ext == "svg" {
            Image::from_svg(&bytes, size)
        } else {
            rot_codec::decode_still(&bytes, &ext, u64::from(size).pow(2))
                .and_then(Image::from_decoded)
        };
        let mut image = r.with_context(|| format!("loading {}", path.display()))?;
        let symbolic = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with("-symbolic"));
        if let Some(data) = Arc::get_mut(&mut image.0) {
            data.symbolic = symbolic;
        }
        Ok(image)
    }

    fn from_decoded(d: rot_codec::Decoded) -> Result<Image> {
        let f = d
            .frames
            .into_iter()
            .next()
            .context("the image has no frames")?;
        Image::from_rgba(f.w, f.h, f.rgba)
    }
}

pub type IconResolver = dyn Fn(&str, u32) -> Option<PathBuf> + Send + Sync;

static RESOLVER: RwLock<Option<Arc<IconResolver>>> = RwLock::new(None);

static RESOLVER_GEN: AtomicU64 = AtomicU64::new(0);

pub fn set_icon_resolver(f: impl Fn(&str, u32) -> Option<PathBuf> + Send + Sync + 'static) {
    if let Ok(mut r) = RESOLVER.write() {
        *r = Some(Arc::new(f));
    }
    RESOLVER_GEN.fetch_add(1, Ordering::Release);
}

pub fn icons_changed() {
    RESOLVER_GEN.fetch_add(1, Ordering::Release);
}

fn global_resolver() -> Option<Arc<IconResolver>> {
    RESOLVER.read().ok()?.clone()
}

pub fn icon(name: &str, px: u32) -> Option<Image> {
    load_named(global_resolver().as_deref(), name, px)
}

fn load_named(resolver: Option<&IconResolver>, name: &str, px: u32) -> Option<Image> {
    for part in name.split(';').filter(|p| !p.is_empty()) {
        let path = if part.starts_with('/') {
            Some(PathBuf::from(part))
        } else {
            resolver.and_then(|r| r(part, px))
        };
        let Some(path) = path else { continue };
        match Image::load(&path, px) {
            Ok(i) => return Some(i),
            Err(e) => eprintln!("rot-ui: icon {part}: {e:#}"),
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct IconKey {
    name: u32,
    px: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ScaleKey {
    id: u64,
    w: u32,
    h: u32,
}

#[derive(Clone)]
enum State {
    Loading,
    Ready(Image),
    Missing,
}

struct Entry {
    epoch: u64,
    state: State,
}

pub(crate) enum Lookup {
    Ready(Image),

    Pending,

    Missing,
}

struct Job {
    key: IconKey,
    epoch: u64,
    name: Arc<str>,
    px: u32,
    resolver: Option<Arc<IconResolver>>,
}

const IMAGE_FILE_MAX: u64 = 256 << 20;

struct Done {
    key: IconKey,
    epoch: u64,
    image: Option<Image>,
}

struct Loader {
    jobs: SyncSender<Job>,
    done: Receiver<Done>,
}

impl Loader {
    fn spawn(wake: Option<crate::env::Wake>) -> Option<Loader> {
        let (jobs, rx) = sync_channel::<Job>(QUEUE_LEN);
        let (tx, done) = channel::<Done>();
        let spawned = std::thread::Builder::new()
            .name("rot-ui-images".into())
            .spawn(move || {
                for job in rx {
                    let image = load_named(job.resolver.as_deref(), &job.name, job.px);
                    let d = Done {
                        key: job.key,
                        epoch: job.epoch,
                        image,
                    };
                    if tx.send(d).is_err() {
                        break;
                    }
                    if let Some(w) = &wake {
                        w();
                    }
                }
            });
        match spawned {
            Ok(_) => Some(Loader { jobs, done }),
            Err(e) => {
                eprintln!("rot-ui: cannot start the image loader: {e}");
                None
            }
        }
    }
}

pub struct ImageStore {
    names: HashMap<Arc<str>, u32>,
    next_name: u32,
    icons: Lru<IconKey, Entry>,
    scaled: Lru<ScaleKey, Image>,

    resolver: Option<Arc<IconResolver>>,
    loader: Option<Loader>,

    generation: u64,

    resolver_gen: u64,
}

impl Default for ImageStore {
    fn default() -> ImageStore {
        ImageStore::new()
    }
}

impl ImageStore {
    pub fn new() -> ImageStore {
        ImageStore {
            names: HashMap::new(),
            next_name: 0,
            icons: Lru::new(IMAGE_BUDGET),
            scaled: Lru::new(SCALED_BUDGET),
            resolver: None,
            loader: None,
            generation: 0,
            resolver_gen: RESOLVER_GEN.load(Ordering::Acquire),
        }
    }

    pub fn set_resolver(
        &mut self,
        f: impl Fn(&str, u32) -> Option<PathBuf> + Send + Sync + 'static,
    ) {
        self.resolver = Some(Arc::new(f));
        self.clear();
    }

    pub fn bytes(&self) -> usize {
        self.icons.bytes() + self.scaled.bytes()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn clear(&mut self) {
        self.icons.clear();
        self.scaled.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    pub(crate) fn resolver_changed(&mut self) -> bool {
        let now = RESOLVER_GEN.load(Ordering::Acquire);
        let changed = now != self.resolver_gen;
        self.resolver_gen = now;
        changed
    }

    fn active_resolver(&self) -> Option<Arc<IconResolver>> {
        self.resolver.clone().or_else(global_resolver)
    }

    fn intern(&mut self, name: &str) -> (u32, Arc<str>) {
        if let Some((a, &id)) = self.names.get_key_value(name) {
            return (id, Arc::clone(a));
        }
        if self.names.len() >= MAX_NAMES {
            self.names.clear();
            self.icons.clear();
        }
        let a: Arc<str> = Arc::from(name);
        let id = self.next_name;
        self.next_name = self.next_name.wrapping_add(1);
        self.names.insert(Arc::clone(&a), id);
        (id, a)
    }

    pub(crate) fn lookup(&mut self, name: &str, px: u32, epoch: u64) -> (IconKey, Lookup) {
        let (id, shared) = self.intern(name);
        let key = IconKey { name: id, px };
        if let Some(e) = self.icons.get(&key)
            && e.epoch == epoch
        {
            let found = match &e.state {
                State::Loading => Lookup::Pending,
                State::Ready(i) => Lookup::Ready(i.clone()),
                State::Missing => Lookup::Missing,
            };
            return (key, found);
        }
        let job = Job {
            key,
            epoch,
            name: shared,
            px,
            resolver: self.active_resolver(),
        };
        if self.loader.is_none() {
            self.loader = Loader::spawn(crate::env::wake());
        }
        let Some(loader) = &self.loader else {
            return (key, self.store(key, epoch, None));
        };
        match loader.jobs.try_send(job) {
            Ok(()) => {
                self.icons.insert(
                    key,
                    Entry {
                        epoch,
                        state: State::Loading,
                    },
                    ENTRY_OVERHEAD,
                );
                (key, Lookup::Pending)
            }

            Err(TrySendError::Full(_)) => {
                self.icons.remove(&key);
                (key, Lookup::Pending)
            }
            Err(TrySendError::Disconnected(_)) => {
                self.loader = None;
                (key, self.store(key, epoch, None))
            }
        }
    }

    pub(crate) fn is_loading(&self, key: IconKey, epoch: u64) -> bool {
        self.icons
            .peek(&key)
            .is_some_and(|e| e.epoch == epoch && matches!(e.state, State::Loading))
    }

    fn store(&mut self, key: IconKey, epoch: u64, image: Option<Image>) -> Lookup {
        let (state, found) = match image {
            Some(i) => (State::Ready(i.clone()), Lookup::Ready(i)),
            None => (State::Missing, Lookup::Missing),
        };
        let cost = match &state {
            State::Ready(i) => i.data().len() + ENTRY_OVERHEAD,
            _ => ENTRY_OVERHEAD,
        };
        if self.icons.insert(key, Entry { epoch, state }, cost) {
            return found;
        }

        eprintln!("rot-ui: an icon is larger than the {IMAGE_BUDGET}-byte image cache");
        self.icons.insert(
            key,
            Entry {
                epoch,
                state: State::Missing,
            },
            ENTRY_OVERHEAD,
        );
        Lookup::Missing
    }

    pub fn poll(&mut self) -> bool {
        self.collect(None)
    }

    fn collect(&mut self, first: Option<Done>) -> bool {
        let mut got: Vec<Done> = first.into_iter().collect();
        if let Some(l) = &self.loader {
            loop {
                match l.done.try_recv() {
                    Ok(d) => got.push(d),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.loader = None;
                        break;
                    }
                }
            }
        }
        let any = !got.is_empty();
        for d in got {
            self.store(d.key, d.epoch, d.image);
        }
        if any {
            self.generation = self.generation.wrapping_add(1);
        }
        any
    }

    pub fn scaled(&mut self, img: &Image, w: u32, h: u32) -> Option<Image> {
        if w == 0 || h == 0 {
            return None;
        }
        if (w, h) == (img.width(), img.height()) {
            return Some(img.clone());
        }
        let key = ScaleKey { id: img.id(), w, h };
        if let Some(i) = self.scaled.get(&key) {
            return Some(i.clone());
        }
        let cost = (w as usize)
            .saturating_mul(h as usize)
            .saturating_mul(4)
            .saturating_add(ENTRY_OVERHEAD);
        if cost > self.scaled.budget() {
            return None;
        }
        let out = resample(img, w, h)?;
        stats::count(Stat::ImageScale);
        self.scaled.insert(key, out.clone(), cost);
        Some(out)
    }
}

fn resample(img: &Image, w: u32, h: u32) -> Option<Image> {
    let src = tiny_skia::PixmapRef::from_bytes(img.data(), img.width(), img.height())?;
    let mut dst = tiny_skia::Pixmap::new(w, h)?;
    let paint = tiny_skia::PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..Default::default()
    };
    let t = tiny_skia::Transform::from_scale(
        w as f32 / img.width() as f32,
        h as f32 / img.height() as f32,
    );
    dst.draw_pixmap(0, 0, src, &paint, t, None);
    Image::from_premultiplied(w, h, dst.take())
}
