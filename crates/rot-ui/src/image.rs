//! Images and icons: decoded premultiplied RGBA, PNG and SVG loaders, the
//! per-thread [`ImageStore`] and the icon resolver an app installs.
//!
//! SVGs are rasterized at the physical size they are shown at (crisp at
//! fractional scales); PNGs are decoded once and scaled **once per size**
//! by [`ImageStore::scaled`], never while painting
//! ([`crate::Painter::image`] only blits exact sizes). Named icons are
//! looked up through the resolver the app sets with [`set_icon_resolver`]
//! (Rot's apps pass `rot_desktop::icons::lookup`; rot-ui knows no icon
//! themes itself).
//!
//! # The store
//!
//! The UI thread never resolves or decodes an icon (`docs/plans/core.md`
//! §3.6). [`ImageStore::lookup`] answers from the cache or, on a miss,
//! records a `Loading` entry and queues the name on a bounded queue (256)
//! to **one** loader thread, `rot-ui-images`. The loader resolves the name
//! (a `;`-separated chain is tried in order), decodes it, sends the result
//! back on a channel and calls the platform's wake hook
//! ([`crate::env::set_wake`]) so the event loop runs. The next
//! [`ImageStore::poll`] stores the results; every [`crate::Ui`] that
//! painted a fallback notices through [`ImageStore::generation`] and
//! damages the widgets that asked.
//!
//! Every entry carries the environment epoch it was loaded under and is a
//! miss once the epoch moves on (a theme or icon-theme change reloads
//! icons lazily; nothing is cleared by hand). The store is bounded in
//! bytes: [`IMAGE_BUDGET`] of decoded images, [`SCALED_BUDGET`] of scaled
//! copies. Image ids are process-unique, so a scaled copy can never be
//! confused with another image's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, bail};
use rot_base::Lru;
use rot_base::stats::{self, Stat};

/// Decoded images kept, in bytes.
pub const IMAGE_BUDGET: usize = 16 << 20;
/// Resampled copies kept, in bytes.
pub const SCALED_BUDGET: usize = 8 << 20;
/// Jobs waiting for the loader thread.
const QUEUE_LEN: usize = 256;
/// Distinct names remembered before the interner starts over.
const MAX_NAMES: usize = 4096;
/// Bookkeeping charged to every cache entry on top of its pixels.
const ENTRY_OVERHEAD: usize = 64;

/// A decoded image: premultiplied RGBA rows, cheap to clone and share
/// across threads (decode on a worker, paint on the UI thread).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image(Arc<ImageData>);

/// Pixels plus a process-unique id (the key of scaled copies). Equality is
/// by content: two equal images may have different ids.
#[derive(Debug)]
struct ImageData {
    id: u64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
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

/// Largest edge accepted from a file (a hostile PNG must not allocate
/// gigabytes).
const MAX_EDGE: u32 = 8192;

impl Image {
    /// From straight (not premultiplied) RGBA pixels.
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
        })))
    }

    /// From premultiplied RGBA pixels (derived images: mips, crops).
    pub(crate) fn from_premultiplied(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        (width > 0 && height > 0 && rgba.len() == width as usize * height as usize * 4).then(|| {
            Image(Arc::new(ImageData {
                id: next_image_id(),
                width,
                height,
                rgba,
            }))
        })
    }

    /// Straight (not premultiplied) RGBA rows, as file formats store them
    /// (thumbnails, saved copies).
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

    /// Process-unique id of these pixels (clones share it).
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    /// Premultiplied RGBA rows.
    pub fn data(&self) -> &[u8] {
        &self.0.rgba
    }

    /// Decode a PNG (any colour type and bit depth).
    pub fn from_png(bytes: &[u8]) -> Result<Image> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = dec.read_info().context("reading the PNG header")?;
        let (w, h) = (r.info().width, r.info().height);
        if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
            bail!("PNG size {w}×{h} is outside 1..={MAX_EDGE}");
        }
        let size = r
            .output_buffer_size()
            .context("PNG output size overflows")?;
        let mut buf = vec![0; size];
        let info = r.next_frame(&mut buf).context("decoding the PNG")?;
        buf.truncate(info.buffer_size());
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => buf
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
            png::ColorType::Indexed => bail!("indexed PNG was not expanded"),
        };
        Image::from_rgba(info.width, info.height, rgba)
    }

    /// Rasterize an SVG to fit a `size`×`size` px box (aspect kept).
    pub fn from_svg(bytes: &[u8], size: u32) -> Result<Image> {
        let size = size.clamp(1, MAX_EDGE);
        let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
            .context("parsing the SVG")?;
        let ts = tree.size();
        let k = size as f32 / ts.width().max(ts.height()).max(1e-3);
        let (w, h) = (
            (crate::geom::px(ts.width() * k, 1.0) as u32).max(1),
            (crate::geom::px(ts.height() * k, 1.0) as u32).max(1),
        );
        let mut pm = tiny_skia::Pixmap::new(w, h).context("allocating the SVG raster")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(k, k),
            &mut pm.as_mut(),
        );
        Ok(Image(Arc::new(ImageData {
            id: next_image_id(),
            width: w,
            height: h,
            rgba: pm.take(),
        })))
    }

    /// Load a PNG or SVG file; SVGs are rasterized for `size` px.
    pub fn load(path: &Path, size: u32) -> Result<Image> {
        let bytes = rot_sys::fsutil::read_bytes_capped(path, IMAGE_FILE_MAX)
            .with_context(|| format!("reading {}", path.display()))?;
        let svg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let r = if svg {
            Image::from_svg(&bytes, size)
        } else {
            Image::from_png(&bytes)
        };
        r.with_context(|| format!("loading {}", path.display()))
    }
}

/// Maps an icon name and physical size to a file.
pub type IconResolver = dyn Fn(&str, u32) -> Option<PathBuf> + Send + Sync;

static RESOLVER: RwLock<Option<Arc<IconResolver>>> = RwLock::new(None);
/// Bumped by every [`set_icon_resolver`]; stores reload when it moves.
static RESOLVER_GEN: AtomicU64 = AtomicU64::new(0);

/// Install the process-wide icon lookup (named icons → files). Without
/// one, named icons are absent and widgets show nothing in their place.
/// The resolver runs on the image loader thread, never on the UI thread.
pub fn set_icon_resolver(f: impl Fn(&str, u32) -> Option<PathBuf> + Send + Sync + 'static) {
    if let Ok(mut r) = RESOLVER.write() {
        *r = Some(Arc::new(f));
    }
    RESOLVER_GEN.fetch_add(1, Ordering::Release);
}

fn global_resolver() -> Option<Arc<IconResolver>> {
    RESOLVER.read().ok()?.clone()
}

/// The icon `name` at `px` physical pixels, resolved and decoded on the
/// calling thread. **For worker threads only** (thumbnailers, exporters):
/// it blocks on file I/O. Widgets use [`crate::PaintCx::icon`], which never
/// does. A name starting with `/` is a path; `a;b;c` is a fallback chain.
pub fn icon(name: &str, px: u32) -> Option<Image> {
    load_named(global_resolver().as_deref(), name, px)
}

/// Resolve and decode the first loadable part of a fallback chain.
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

/// An interned icon name and a physical size: the key of a decoded icon.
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
    /// The environment epoch the request was made under.
    epoch: u64,
    state: State,
}

/// What [`ImageStore::lookup`] knows about an icon right now.
pub(crate) enum Lookup {
    Ready(Image),
    /// Requested; the result will arrive (see [`ImageStore::generation`]).
    Pending,
    /// Resolved to nothing.
    Missing,
}

struct Job {
    key: IconKey,
    epoch: u64,
    name: Arc<str>,
    px: u32,
    resolver: Option<Arc<IconResolver>>,
}

/// Largest image file the loader reads.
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
    /// Start the `rot-ui-images` thread. It ends when the store (and with
    /// it the job sender) is dropped.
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

/// Decoded icons and scaled copies of one thread's [`crate::Env`].
pub struct ImageStore {
    /// Interned names; an id is never reused, so a late result of a
    /// forgotten name cannot land on another one.
    names: HashMap<Arc<str>, u32>,
    next_name: u32,
    icons: Lru<IconKey, Entry>,
    scaled: Lru<ScaleKey, Image>,
    /// Resolve on the calling thread (tests).
    sync: bool,
    /// This store's own resolver; the process-wide one when unset.
    resolver: Option<Arc<IconResolver>>,
    loader: Option<Loader>,
    /// Changes whenever a result arrives or the store is cleared.
    generation: u64,
    /// [`RESOLVER_GEN`] as of the last [`ImageStore::resolver_changed`].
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
            sync: false,
            resolver: None,
            loader: None,
            generation: 0,
            resolver_gen: RESOLVER_GEN.load(Ordering::Acquire),
        }
    }

    /// Make the whole path synchronous: a miss resolves and decodes on the
    /// calling thread and is answered at once. For tests.
    pub fn set_sync(&mut self, on: bool) {
        self.sync = on;
    }

    /// Use `f` instead of the process-wide resolver for this store.
    pub fn set_resolver(
        &mut self,
        f: impl Fn(&str, u32) -> Option<PathBuf> + Send + Sync + 'static,
    ) {
        self.resolver = Some(Arc::new(f));
        self.clear();
    }

    /// Bytes held by decoded and scaled images.
    pub fn bytes(&self) -> usize {
        self.icons.bytes() + self.scaled.bytes()
    }

    /// Changes whenever a result arrives or the store is cleared: a widget
    /// that painted a fallback asks again when it differs from the value it
    /// saw.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Forget every icon and scaled copy; waiting widgets ask again.
    pub fn clear(&mut self) {
        self.icons.clear();
        self.scaled.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// True once per [`set_icon_resolver`] since the last call.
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
            // Entries of forgotten names would never be asked for again.
            self.names.clear();
            self.icons.clear();
        }
        let a: Arc<str> = Arc::from(name);
        let id = self.next_name;
        self.next_name = self.next_name.wrapping_add(1);
        self.names.insert(Arc::clone(&a), id);
        (id, a)
    }

    /// The icon `name` at `px` physical pixels under `epoch`. A miss is
    /// queued for the loader (or resolved inline in sync mode) and answers
    /// [`Lookup::Pending`]; the lookup itself never blocks and a hit never
    /// allocates.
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
        if self.sync {
            let image = load_named(self.active_resolver().as_deref(), name, px);
            return (key, self.store(key, epoch, image));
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
            // A full queue: leave no entry, so the next result (which wakes
            // the waiting widgets) makes them ask again.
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

    /// Is the icon still being loaded under `epoch`? (An absent entry is
    /// not: the widget asks again.)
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
        // Larger than the whole budget: show it nowhere rather than decode
        // it again at every paint.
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

    /// Store the results the loader has finished. True if any arrived.
    pub fn poll(&mut self) -> bool {
        self.collect(None)
    }

    /// [`poll`](Self::poll), first waiting up to `timeout` for a result.
    #[cfg(test)]
    fn poll_timeout(&mut self, timeout: std::time::Duration) -> bool {
        let first = self
            .loader
            .as_ref()
            .and_then(|l| l.done.recv_timeout(timeout).ok());
        self.collect(first)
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

    /// `img` resampled to exactly `w`×`h` (premultiplied, bilinear), once
    /// per image and size: later calls clone the cached copy. `None` when
    /// the size is empty or the copy would not fit the cache (the caller
    /// then blits the original with [`crate::Painter::image_nearest`]).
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

/// Bilinear resample of premultiplied pixels to `w`×`h`.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×1 RGBA PNG: opaque red, half-transparent blue.
    pub(crate) fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 2, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255, 0, 0, 255, 128])
                .unwrap();
        }
        out
    }

    #[test]
    fn png_decodes_premultiplied_and_svg_rasterizes_at_size() {
        let i = Image::from_png(&tiny_png()).unwrap();
        assert_eq!((i.width(), i.height()), (2, 1));
        assert_eq!(&i.data()[..4], &[255, 0, 0, 255]);
        assert_eq!(&i.data()[4..], &[0, 0, 128, 128], "premultiplied");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#00ff00"/></svg>"##;
        let s = Image::from_svg(svg, 24).unwrap();
        assert_eq!((s.width(), s.height()), (24, 12));
        let mid = (6 * 24 + 12) * 4;
        assert_eq!(&s.data()[mid..mid + 4], &[0, 255, 0, 255]);
        assert!(Image::from_png(b"not a png").is_err());
    }

    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    /// A temp dir holding `x.png`, removed on drop.
    struct Dir(PathBuf);
    impl Dir {
        fn new(tag: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("rot-ui-img-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            rot_sys::fsutil::atomic_write(&d.join("x.png"), &tiny_png(), 0o644).unwrap();
            Dir(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn wait_ready(st: &mut ImageStore, name: &str, px: u32, epoch: u64) -> Image {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            st.poll_timeout(Duration::from_millis(100));
            if let (_, Lookup::Ready(i)) = st.lookup(name, px, epoch) {
                return i;
            }
            assert!(Instant::now() < end, "{name} never arrived");
        }
    }

    #[test]
    fn a_miss_is_answered_at_once_and_resolved_on_the_loader_thread() {
        let dir = Dir::new("async");
        let ids = Arc::new(Mutex::new(Vec::new()));
        let (rec, p) = (Arc::clone(&ids), dir.0.join("x.png"));
        let mut st = ImageStore::new();
        st.set_resolver(move |name, _| {
            rec.lock().unwrap().push(std::thread::current().id());
            (name == "x").then(|| p.clone())
        });
        let gen0 = st.generation();
        assert!(matches!(st.lookup("x", 16, 1).1, Lookup::Pending));
        let (key, _) = st.lookup("x", 16, 1);
        assert!(st.is_loading(key, 1), "queued once, then loading");
        let img = wait_ready(&mut st, "x", 16, 1);
        assert_eq!((img.width(), img.height()), (2, 1));
        assert_ne!(st.generation(), gen0, "waiters learn of the arrival");
        let ids = ids.lock().unwrap();
        assert_eq!(ids.len(), 1, "one job for any number of lookups");
        assert_ne!(ids[0], std::thread::current().id());
    }

    #[test]
    fn a_stale_epoch_is_a_miss_and_a_fallback_chain_takes_the_first_hit() {
        let dir = Dir::new("chain");
        let (calls, p) = (Arc::new(AtomicUsize::new(0)), dir.0.join("x.png"));
        let n = Arc::clone(&calls);
        let mut st = ImageStore::new();
        st.set_sync(true);
        st.set_resolver(move |name, _| {
            n.fetch_add(1, Ordering::Relaxed);
            (name == "x").then(|| p.clone())
        });
        assert!(matches!(st.lookup("nope;x", 16, 1).1, Lookup::Ready(_)));
        let after_first = calls.load(Ordering::Relaxed);
        assert_eq!(after_first, 2, "nope, then x");
        assert!(matches!(st.lookup("nope;x", 16, 1).1, Lookup::Ready(_)));
        assert_eq!(calls.load(Ordering::Relaxed), after_first, "cached");
        assert!(matches!(st.lookup("nope;x", 16, 2).1, Lookup::Ready(_)));
        assert!(calls.load(Ordering::Relaxed) > after_first, "new epoch");
        assert!(matches!(st.lookup("nope", 16, 2).1, Lookup::Missing));
    }

    #[test]
    fn scaling_happens_once_per_image_and_size() {
        stats::reset();
        let img = Image::from_png(&tiny_png()).unwrap();
        let mut st = ImageStore::new();
        let a = st.scaled(&img, 8, 4).unwrap();
        assert_eq!((a.width(), a.height()), (8, 4));
        assert_eq!(&a.data()[..4], &[255, 0, 0, 255], "red stays red");
        let b = st.scaled(&img, 8, 4).unwrap();
        assert_eq!(a.id(), b.id(), "the cached copy");
        assert_eq!(stats::get(Stat::ImageScale), 1);
        st.scaled(&img, 6, 3).unwrap();
        assert_eq!(stats::get(Stat::ImageScale), 2);
        assert_eq!(st.scaled(&img, 2, 1).unwrap().id(), img.id(), "exact size");
        assert!(st.scaled(&img, 0, 4).is_none());
        assert!(
            st.scaled(&img, 1 << 15, 1 << 15).is_none(),
            "too big to cache"
        );
    }

    #[test]
    fn the_caches_stay_inside_their_byte_budgets() {
        let img = Image::from_png(&tiny_png()).unwrap();
        let mut st = ImageStore::new();
        // Ten 2 MiB copies are 20 MiB: the oldest must go.
        for w in 1024..1034 {
            st.scaled(&img, w, 512);
        }
        assert!(st.bytes() <= IMAGE_BUDGET + SCALED_BUDGET);
        assert!(st.scaled.bytes() <= SCALED_BUDGET);
        assert!(st.scaled.len() < 10);
    }

    #[test]
    fn equal_pixels_compare_equal_with_distinct_ids() {
        let a = Image::from_png(&tiny_png()).unwrap();
        let b = Image::from_png(&tiny_png()).unwrap();
        assert_eq!(a, b);
        assert_ne!(a.id(), b.id());
        assert_eq!(a.id(), a.clone().id());
    }
}
