use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use mupdf::pdf::{PdfAnnotationType, PdfDocument, PdfWriteOptions, WidgetType};
use mupdf::{
    Colorspace, Device, Document, IRect, Matrix, MetadataName, Pixmap, Quad, Rect,
    TextBlockContent, TextPageFlags,
};
use rot_base::round_step;
use rot_ui::{Image, Waker};

pub const TILE: i32 = 512;
pub const REFLOW_PAGE: (f32, f32) = (480.0, 640.0);
pub const NOTE_SIZE: f32 = 20.0;
const BUCKETS_PER_OCTAVE: f64 = 64.0;
const SIZE_CHUNK: usize = 64;
const SEARCH_HITS: u32 = 512;
const SNAPSHOTS: usize = 8;

const SAVE_SUFFIX: &str = ".rot-reader.tmp";

pub type Rc4 = [f32; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub page: u32,
    pub bucket: i16,
    pub rot: u8,
    pub night: bool,
    pub tx: u16,
    pub ty: u16,
}

pub fn bucket_for(scale: f32) -> i16 {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    round_step(f64::from(s).log2() * BUCKETS_PER_OCTAVE, 1.0).clamp(-512.0, 640.0) as i16
}

pub fn bucket_scale(bucket: i16) -> f32 {
    2f32.powf(f32::from(bucket) / BUCKETS_PER_OCTAVE as f32)
}

pub fn device_size(size: (f32, f32), rot: u8, scale: f32) -> (i32, i32) {
    let (w, h) = if rot.is_multiple_of(2) {
        size
    } else {
        (size.1, size.0)
    };
    (
        ((w * scale).ceil() as i32).max(1),
        ((h * scale).ceil() as i32).max(1),
    )
}

#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub title: String,
    pub page: Option<usize>,
    pub uri: Option<String>,
    pub children: Vec<OutlineItem>,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub pages: usize,
    pub reflowable: bool,
    pub pdf: bool,
    pub meta: Vec<(&'static str, String)>,
    pub outline: Vec<OutlineItem>,
    pub first: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Page(usize),
    Uri(String),
}

#[derive(Clone, Debug)]
pub struct Ch {
    pub ch: char,
    pub rect: Rc4,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub rect: Rc4,
    pub chars: Vec<Ch>,
}

#[derive(Clone, Debug)]
pub struct LinkBox {
    pub rect: Rc4,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Check,
    Radio,
    Choice,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub rect: Rc4,
    pub xref: i32,
    pub kind: FieldKind,
    pub value: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Markup,
    Note,
}

#[derive(Clone, Debug)]
pub struct Mark {
    pub rect: Rc4,
    pub kind: MarkKind,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct PageData {
    pub page: usize,
    pub lines: Vec<Line>,
    pub links: Vec<LinkBox>,
    pub fields: Vec<Field>,
    pub marks: Vec<Mark>,
}

pub enum Request {
    Authenticate(String),
    Render {
        key: TileKey,
        epoch: u64,
    },
    Page(usize),
    Thumb {
        page: usize,
        edge: f32,
    },
    Search {
        id: u64,
        needle: String,
    },
    CancelSearch,
    Reflow {
        em: f32,
    },
    Highlight {
        page: usize,
        rects: Vec<Rc4>,
    },
    Note {
        page: usize,
        at: (f32, f32),
        text: String,
    },
    DeleteMark {
        page: usize,
        index: usize,
    },
    SetField {
        page: usize,
        xref: i32,
        value: String,
    },
    EditPage(PageEdit),
    UndoPages,
    RedoPages,
    Save,
    SaveAs(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quarter {
    Right,
    Left,
}

impl Quarter {
    fn degrees(self) -> i32 {
        match self {
            Quarter::Right => 90,
            Quarter::Left => 270,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageEdit {
    Delete(Vec<usize>),
    Move { from: usize, to: usize },
    Turn { pages: Vec<usize>, toward: Quarter },
}

impl PageEdit {
    pub fn map(&self, old: usize) -> Option<usize> {
        match self {
            PageEdit::Delete(gone) => {
                (!gone.contains(&old)).then(|| old - gone.iter().filter(|g| **g < old).count())
            }
            PageEdit::Move { from, to } => Some(if old == *from {
                *to
            } else if from < to && old > *from && old <= *to {
                old - 1
            } else if to < from && old >= *to && old < *from {
                old + 1
            } else {
                old
            }),
            PageEdit::Turn { .. } => Some(old),
        }
    }

    pub fn lands_on(&self, page: usize, pages: usize) -> usize {
        match self {
            PageEdit::Delete(gone) => {
                let first = gone.iter().copied().min().unwrap_or(page);
                first.min(pages.saturating_sub(gone.len() + 1))
            }
            PageEdit::Move { to, .. } => *to,
            PageEdit::Turn { .. } => page,
        }
    }
}

pub struct Reply {
    pub doc: u64,
    pub body: Body,
}

pub enum Body {
    Locked,
    Failed(String),
    Opened(Box<Info>),
    Sizes {
        start: usize,
        sizes: Vec<(f32, f32)>,
    },
    Tile(TileKey, Image),
    TileFailed(TileKey),
    Page(Arc<PageData>),
    Thumb(usize, Image),
    Hits {
        id: u64,
        page: usize,
        rects: Vec<Rc4>,
    },
    SearchDone(u64),
    Edited(Result<usize, String>),
    PageEditFailed(String),
    Saved(Result<(), String>),
}

#[derive(Clone)]
pub struct Handle {
    tx: Sender<Request>,
    epoch: Arc<AtomicU64>,
}

impl Handle {
    pub fn send(&self, r: Request) -> bool {
        self.tx.send(r).is_ok()
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Relaxed)
    }

    pub fn bump(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::Relaxed) + 1
    }
}

pub fn spawn(id: u64, path: PathBuf, waker: Waker) -> std::io::Result<Handle> {
    let (tx, rx) = channel();
    let epoch = Arc::new(AtomicU64::new(0));
    let shared = epoch.clone();
    std::thread::Builder::new()
        .name("reader-engine".into())
        .spawn(move || run(id, &path, &rx, &waker, &shared))?;
    Ok(Handle { tx, epoch })
}

enum Doc {
    Plain(Document),
    Pdf(PdfDocument),
}

impl Doc {
    fn d(&self) -> &Document {
        match self {
            Doc::Plain(d) => d,
            Doc::Pdf(p) => p,
        }
    }

    fn d_mut(&mut self) -> &mut Document {
        match self {
            Doc::Plain(d) => d,
            Doc::Pdf(p) => p,
        }
    }
}

struct Search {
    id: u64,
    needle: String,
    next: usize,
}

struct Engine {
    id: u64,
    path: PathBuf,
    doc: Doc,
    converted: bool,
    waker: Waker,
    undo: Vec<Vec<u8>>,
    redo: Vec<Vec<u8>>,
}

fn open(path: &Path) -> Result<Doc, String> {
    let d = Document::open(path).map_err(|e| e.to_string())?;
    if d.is_pdf() {
        PdfDocument::try_from(d)
            .map(Doc::Pdf)
            .map_err(|e| e.to_string())
    } else {
        Ok(Doc::Plain(d))
    }
}

fn quad_rect(q: &Quad) -> Rc4 {
    let xs = [q.ul.x, q.ur.x, q.ll.x, q.lr.x];
    let ys = [q.ul.y, q.ur.y, q.ll.y, q.lr.y];
    [
        xs.iter().copied().fold(f32::MAX, f32::min),
        ys.iter().copied().fold(f32::MAX, f32::min),
        xs.iter().copied().fold(f32::MIN, f32::max),
        ys.iter().copied().fold(f32::MIN, f32::max),
    ]
}

fn rel(r: &Rect, origin: (f32, f32)) -> Rc4 {
    [
        r.x0 - origin.0,
        r.y0 - origin.1,
        r.x1 - origin.0,
        r.y1 - origin.1,
    ]
}

fn rel4(r: Rc4, origin: (f32, f32)) -> Rc4 {
    [
        r[0] - origin.0,
        r[1] - origin.1,
        r[2] - origin.0,
        r[3] - origin.1,
    ]
}

fn absolute(r: Rc4, origin: (f32, f32)) -> Rect {
    Rect::new(
        r[0] + origin.0,
        r[1] + origin.1,
        r[2] + origin.0,
        r[3] + origin.1,
    )
}

fn outline_items(o: &[mupdf::Outline]) -> Vec<OutlineItem> {
    o.iter()
        .map(|x| OutlineItem {
            title: x.title.clone(),
            page: x.dest.map(|d| d.loc.page_number as usize),
            uri: x.uri.clone().filter(|u| x.dest.is_none() && !u.is_empty()),
            children: outline_items(&x.down),
        })
        .collect()
}

fn matrix(origin: (f32, f32), size: (f32, f32), rot: u8, s: f32) -> Matrix {
    let (w, h) = size;
    let (a, b, c, d, e, f) = match rot % 4 {
        0 => (s, 0.0, 0.0, s, 0.0, 0.0),
        1 => (0.0, s, -s, 0.0, h * s, 0.0),
        2 => (-s, 0.0, 0.0, -s, w * s, h * s),
        _ => (0.0, -s, s, 0.0, 0.0, w * s),
    };
    Matrix::new(
        a,
        b,
        c,
        d,
        e - (a * origin.0 + c * origin.1),
        f - (b * origin.0 + d * origin.1),
    )
}

fn to_image(pix: &Pixmap) -> Option<Image> {
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let n = pix.n() as usize;
    let stride = usize::try_from(pix.stride()).ok()?;
    let samples = pix.samples();
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let start = y * stride;
        let row = samples.get(start..start + w * n)?;
        for px in row.chunks_exact(n) {
            match px {
                [r, g, b, ..] => out.extend_from_slice(&[*r, *g, *b, 255]),
                [g] => out.extend_from_slice(&[*g, *g, *g, 255]),
                _ => return None,
            }
        }
    }
    Image::from_rgba(w as u32, h as u32, out).ok()
}

fn run(id: u64, path: &Path, rx: &Receiver<Request>, waker: &Waker, epoch: &AtomicU64) {
    let send = |body: Body| waker.send(Reply { doc: id, body });
    let converted = crate::convert::needs_conversion(path);
    let opened = crate::convert::to_pdf(path).and_then(|p| open(&p));
    let doc = match opened {
        Ok(d) => d,
        Err(e) => {
            send(Body::Failed(e));
            return;
        }
    };
    let mut eng = Engine {
        id,
        path: path.to_path_buf(),
        doc,
        converted,
        waker: waker.clone(),
        undo: Vec::new(),
        redo: Vec::new(),
    };
    let mut ready = false;
    let mut sizing: Option<usize> = None;
    let mut renders: Vec<(TileKey, u64)> = Vec::new();
    let mut search: Option<Search> = None;
    if eng.locked() {
        send(Body::Locked);
    } else {
        ready = eng.announce(&mut sizing);
    }
    loop {
        let busy = !renders.is_empty() || search.is_some() || sizing.is_some();
        let next = if busy {
            match rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => return,
            }
        };
        if let Some(req) = next {
            if !eng.accept(req, &mut ready, &mut sizing, &mut renders, &mut search) {
                return;
            }
            continue;
        }
        if let Some((key, ep)) = renders.pop() {
            if ep >= epoch.load(Ordering::Relaxed) {
                let body = match eng.tile(key) {
                    Ok(img) => Body::Tile(key, img),
                    Err(_) => Body::TileFailed(key),
                };
                if !send(body) {
                    return;
                }
            }
            continue;
        }
        if let Some(start) = sizing {
            let next = eng.sizes(start);
            sizing = next;
            continue;
        }
        if let Some(s) = &mut search {
            let done = eng.search_step(s);
            if done {
                let id = s.id;
                search = None;
                if !send(Body::SearchDone(id)) {
                    return;
                }
            }
        }
    }
}

impl Engine {
    fn send(&self, body: Body) -> bool {
        self.waker.send(Reply { doc: self.id, body })
    }

    fn locked(&self) -> bool {
        self.doc.d().needs_password().unwrap_or(false)
    }

    fn announce(&mut self, sizing: &mut Option<usize>) -> bool {
        let d = self.doc.d();
        let pages = match d.page_count() {
            Ok(n) if n > 0 => n as usize,
            Ok(_) => {
                self.send(Body::Failed("The document has no pages.".into()));
                return false;
            }
            Err(e) => {
                self.send(Body::Failed(e.to_string()));
                return false;
            }
        };
        let first = d
            .load_page(0)
            .and_then(|p| p.bounds())
            .map_or((612.0, 792.0), |b| (b.x1 - b.x0, b.y1 - b.y0));
        let mut meta = Vec::new();
        for (label, name) in [
            ("Title", MetadataName::Title),
            ("Author", MetadataName::Author),
            ("Subject", MetadataName::Subject),
            ("Keywords", MetadataName::Keywords),
            ("Creator", MetadataName::Creator),
            ("Producer", MetadataName::Producer),
            ("Created", MetadataName::CreationDate),
            ("Modified", MetadataName::ModDate),
            ("Format", MetadataName::Format),
            ("Encryption", MetadataName::Encryption),
        ] {
            if let Ok(v) = d.metadata(name)
                && !v.trim().is_empty()
            {
                meta.push((label, v));
            }
        }
        let outline = d.outlines().map(|o| outline_items(&o)).unwrap_or_default();
        let info = Info {
            pages,
            reflowable: d.is_reflowable().unwrap_or(false),
            pdf: d.is_pdf() && !self.converted,
            meta,
            outline,
            first,
        };
        *sizing = Some(0);
        self.send(Body::Opened(Box::new(info)))
    }

    fn sizes(&self, start: usize) -> Option<usize> {
        let d = self.doc.d();
        let total = d.page_count().ok()? as usize;
        let end = (start + SIZE_CHUNK).min(total);
        let sizes: Vec<(f32, f32)> = (start..end)
            .map(|n| {
                d.load_page(n as i32)
                    .and_then(|p| p.bounds())
                    .map_or((0.0, 0.0), |b| (b.x1 - b.x0, b.y1 - b.y0))
            })
            .collect();
        self.send(Body::Sizes { start, sizes });
        (end < total).then_some(end)
    }

    fn accept(
        &mut self,
        req: Request,
        ready: &mut bool,
        sizing: &mut Option<usize>,
        renders: &mut Vec<(TileKey, u64)>,
        search: &mut Option<Search>,
    ) -> bool {
        match req {
            Request::Authenticate(pw) => {
                if *ready {
                    return true;
                }
                let verdict = self.doc.d_mut().authenticate(&pw);
                rot_ui::wipe(pw);
                match verdict {
                    Ok(true) => *ready = self.announce(sizing),
                    Ok(false) => {
                        return self.send(Body::Locked);
                    }
                    Err(e) => return self.send(Body::Failed(e.to_string())),
                }
                true
            }
            _ if !*ready => true,
            Request::Render { key, epoch } => {
                renders.push((key, epoch));
                true
            }
            Request::Page(n) => match self.page_data(n) {
                Some(p) => self.send(Body::Page(Arc::new(p))),
                None => true,
            },
            Request::Thumb { page, edge } => match self.thumb(page, edge) {
                Some(img) => self.send(Body::Thumb(page, img)),
                None => true,
            },
            Request::Search { id, needle } => {
                *search = (!needle.is_empty()).then_some(Search {
                    id,
                    needle,
                    next: 0,
                });
                if search.is_none() {
                    return self.send(Body::SearchDone(id));
                }
                true
            }
            Request::CancelSearch => {
                *search = None;
                true
            }
            Request::Reflow { em } => {
                renders.clear();
                let (w, h) = REFLOW_PAGE;
                match self.doc.d_mut().layout(w, h, em) {
                    Ok(()) => self.announce(sizing) || true,
                    Err(e) => self.send(Body::Failed(e.to_string())),
                }
            }
            Request::Highlight { page, rects } => {
                let r = self.highlight(page, &rects);
                self.send(Body::Edited(r.map(|()| page)))
            }
            Request::Note { page, at, text } => {
                let r = self.note(page, at, &text);
                self.send(Body::Edited(r.map(|()| page)))
            }
            Request::DeleteMark { page, index } => {
                let r = self.delete_mark(page, index);
                self.send(Body::Edited(r.map(|()| page)))
            }
            Request::SetField { page, xref, value } => {
                let r = self.set_field(page, xref, &value);
                self.send(Body::Edited(r.map(|()| page)))
            }
            Request::EditPage(edit) => {
                self.rearrange(renders, search, sizing, |e| e.edit_page(&edit))
            }
            Request::UndoPages => self.rearrange(renders, search, sizing, Engine::undo_pages),
            Request::RedoPages => self.rearrange(renders, search, sizing, Engine::redo_pages),
            Request::Save => {
                let r = self.save();
                self.send(Body::Saved(r))
            }
            Request::SaveAs(target) => {
                let r = self.save_as(&target);
                self.send(Body::Saved(r))
            }
        }
    }

    fn tile(&self, key: TileKey) -> Result<Image, String> {
        let err = |e: mupdf::Error| e.to_string();
        let page = self.doc.d().load_page(key.page as i32).map_err(err)?;
        let b = page.bounds().map_err(err)?;
        let size = (b.x1 - b.x0, b.y1 - b.y0);
        let s = bucket_scale(key.bucket);
        let m = matrix((b.x0, b.y0), size, key.rot, s);
        let (dw, dh) = device_size(size, key.rot, s);
        let x0 = i32::from(key.tx) * TILE;
        let y0 = i32::from(key.ty) * TILE;
        let rect = IRect {
            x0,
            y0,
            x1: (x0 + TILE).min(dw),
            y1: (y0 + TILE).min(dh),
        };
        if rect.x1 <= rect.x0 || rect.y1 <= rect.y0 {
            return Err("tile outside the page".into());
        }
        let mut pix = Pixmap::new_with_rect(&Colorspace::device_rgb(), rect, false).map_err(err)?;
        pix.clear_with(255).map_err(err)?;
        {
            let dev = Device::from_pixmap_with_clip(&pix, rect).map_err(err)?;
            page.run(&dev, &m).map_err(err)?;
        }
        if key.night {
            pix.invert().map_err(err)?;
        }
        to_image(&pix).ok_or_else(|| "unsupported pixel format".to_string())
    }

    fn thumb(&self, n: usize, edge: f32) -> Option<Image> {
        let page = self.doc.d().load_page(n as i32).ok()?;
        let b = page.bounds().ok()?;
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        let s = edge / w.max(h).max(1.0);
        let m = matrix((b.x0, b.y0), (w, h), 0, s);
        let pix = page
            .to_pixmap(&m, &Colorspace::device_rgb(), false, true)
            .ok()?;
        to_image(&pix)
    }

    fn page_data(&self, n: usize) -> Option<PageData> {
        let page = self.doc.d().load_page(n as i32).ok()?;
        let b = page.bounds().ok()?;
        let origin = (b.x0, b.y0);
        let mut data = PageData {
            page: n,
            ..PageData::default()
        };
        if let Ok(tp) = page.to_text_page(TextPageFlags::empty()) {
            for block in tp.structured().blocks {
                if let TextBlockContent::Text { lines } = block.content {
                    for l in lines {
                        data.lines.push(Line {
                            rect: rel(&l.bounds, origin),
                            chars: l
                                .chars
                                .iter()
                                .map(|c| Ch {
                                    ch: c.ch,
                                    rect: rel4(quad_rect(&c.quad), origin),
                                })
                                .collect(),
                        });
                    }
                }
            }
        }
        if let Ok(links) = page.links() {
            for l in links {
                let target = match l.dest {
                    Some(d) => Some(Target::Page(d.loc.page_number as usize)),
                    None if !l.uri.is_empty() => Some(Target::Uri(l.uri.clone())),
                    None => None,
                };
                if let Some(target) = target {
                    data.links.push(LinkBox {
                        rect: rel(&l.bounds, origin),
                        target,
                    });
                }
            }
        }
        if let Doc::Pdf(pdf) = &self.doc
            && let Ok(pp) = pdf.load_pdf_page(n as i32)
        {
            for mut w in pp.widgets() {
                let Ok(ty) = w.r#type() else { continue };
                let kind = match ty {
                    WidgetType::Text => FieldKind::Text,
                    WidgetType::Checkbox => FieldKind::Check,
                    WidgetType::RadioButton => FieldKind::Radio,
                    WidgetType::Combobox | WidgetType::Listbox => FieldKind::Choice,
                    _ => continue,
                };
                if w.is_readonly().unwrap_or(false) {
                    continue;
                }
                let (Ok(xref), Ok(bounds)) = (w.xref(), w.annotation().bounds()) else {
                    continue;
                };
                data.fields.push(Field {
                    rect: rel(&bounds, origin),
                    xref,
                    kind,
                    value: w.value().ok().flatten().unwrap_or_default(),
                    label: w.name().ok().flatten().unwrap_or_default(),
                });
                let _ = w.update();
            }
            for a in pp.annotations() {
                let kind = match a.r#type() {
                    Ok(
                        PdfAnnotationType::Highlight
                        | PdfAnnotationType::Underline
                        | PdfAnnotationType::Squiggly
                        | PdfAnnotationType::StrikeOut,
                    ) => MarkKind::Markup,
                    Ok(PdfAnnotationType::Text | PdfAnnotationType::FreeText) => MarkKind::Note,
                    _ => continue,
                };
                let Ok(bounds) = a.bounds() else { continue };
                data.marks.push(Mark {
                    rect: rel(&bounds, origin),
                    kind,
                    text: a.contents().ok().flatten().unwrap_or_default().to_string(),
                });
            }
        }
        Some(data)
    }

    fn search_step(&self, s: &mut Search) -> bool {
        let d = self.doc.d();
        let total = d.page_count().map_or(0, |n| n as usize);
        if s.next >= total {
            return true;
        }
        let n = s.next;
        s.next += 1;
        let Ok(page) = d.load_page(n as i32) else {
            return s.next >= total;
        };
        let origin = page.bounds().map_or((0.0, 0.0), |b| (b.x0, b.y0));
        if let Ok(hits) = page.search(&s.needle, SEARCH_HITS)
            && !hits.is_empty()
        {
            let rects = hits.iter().map(|q| rel4(quad_rect(q), origin)).collect();
            self.send(Body::Hits {
                id: s.id,
                page: n,
                rects,
            });
        }
        s.next >= total
    }

    fn pdf(&self) -> Result<&PdfDocument, String> {
        match &self.doc {
            Doc::Pdf(p) => Ok(p),
            Doc::Plain(_) => Err("Only PDF documents can be annotated or filled in.".into()),
        }
    }

    fn highlight(&mut self, n: usize, rects: &[Rc4]) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let pdf = self.pdf()?;
        let mut page = pdf.load_pdf_page(n as i32).map_err(err)?;
        let origin = page.bounds().map_err(err)?;
        let quads: Vec<Quad> = rects
            .iter()
            .map(|r| absolute(*r, (origin.x0, origin.y0)).quad())
            .collect();
        page.add_highlight_annotation(quads).map_err(err)?;
        page.update().map_err(err)?;
        Ok(())
    }

    fn note(&mut self, n: usize, at: (f32, f32), text: &str) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let pdf = self.pdf()?;
        let mut page = pdf.load_pdf_page(n as i32).map_err(err)?;
        let origin = page.bounds().map_err(err)?;
        let rect = Rect::new(
            at.0 + origin.x0,
            at.1 + origin.y0,
            at.0 + origin.x0 + NOTE_SIZE,
            at.1 + origin.y0 + NOTE_SIZE,
        );
        page.add_text_annotation(rect, text).map_err(err)?;
        page.update().map_err(err)?;
        Ok(())
    }

    fn delete_mark(&mut self, n: usize, index: usize) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let pdf = self.pdf()?;
        let mut page = pdf.load_pdf_page(n as i32).map_err(err)?;
        let target = page
            .annotations()
            .filter(|a| {
                matches!(
                    a.r#type(),
                    Ok(PdfAnnotationType::Highlight
                        | PdfAnnotationType::Underline
                        | PdfAnnotationType::Squiggly
                        | PdfAnnotationType::StrikeOut
                        | PdfAnnotationType::Text
                        | PdfAnnotationType::FreeText)
                )
            })
            .nth(index)
            .ok_or_else(|| "The annotation no longer exists.".to_string())?;
        page.delete_annotation(target).map_err(err)?;
        page.update().map_err(err)?;
        Ok(())
    }

    fn set_field(&mut self, n: usize, xref: i32, value: &str) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let Doc::Pdf(pdf) = &mut self.doc else {
            return Err("Only PDF documents can be filled in.".into());
        };
        let page = pdf.load_pdf_page(n as i32).map_err(err)?;
        let mut w = page
            .load_widget(xref)
            .map_err(err)?
            .ok_or_else(|| "The form field no longer exists.".to_string())?;
        w.set_value(pdf, value, false).map_err(err)?;
        let _ = w.update();
        Ok(())
    }

    fn rearrange(
        &mut self,
        renders: &mut Vec<(TileKey, u64)>,
        search: &mut Option<Search>,
        sizing: &mut Option<usize>,
        op: impl FnOnce(&mut Engine) -> Result<(), String>,
    ) -> bool {
        renders.clear();
        *search = None;
        match op(self) {
            Ok(()) => {
                self.announce(sizing);
                true
            }
            Err(e) => self.send(Body::PageEditFailed(e)),
        }
    }

    fn snapshot(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        self.pdf()?
            .write_to(&mut bytes)
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), String> {
        let pdf = PdfDocument::from_bytes(bytes).map_err(|e| e.to_string())?;
        self.doc = Doc::Pdf(pdf);
        Ok(())
    }

    fn undo_pages(&mut self) -> Result<(), String> {
        let before = self
            .undo
            .pop()
            .ok_or_else(|| "There is nothing to undo.".to_string())?;
        let now = self.snapshot()?;
        self.restore(&before)?;
        self.redo.push(now);
        Ok(())
    }

    fn redo_pages(&mut self) -> Result<(), String> {
        let after = self
            .redo
            .pop()
            .ok_or_else(|| "There is nothing to redo.".to_string())?;
        let now = self.snapshot()?;
        self.restore(&after)?;
        self.undo.push(now);
        Ok(())
    }

    fn edit_page(&mut self, edit: &PageEdit) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let before = self.snapshot()?;
        let Doc::Pdf(pdf) = &mut self.doc else {
            return Err("Only PDF documents can be rearranged.".into());
        };
        let count = pdf.page_count().map_err(err)? as usize;
        match edit {
            PageEdit::Delete(gone) if gone.len() >= count => {
                return Err("A document needs at least one page.".to_string());
            }
            PageEdit::Delete(gone) => pdf.delete_pages(gone.clone()).map_err(err)?,
            PageEdit::Move { from, to } => pdf.move_page(*from, *to).map_err(err)?,
            PageEdit::Turn { pages, toward } => {
                for n in pages {
                    let mut page = pdf.load_pdf_page(*n as i32).map_err(err)?;
                    let turned = (page.rotation().map_err(err)? + toward.degrees()).rem_euclid(360);
                    page.set_rotation(turned).map_err(err)?;
                }
            }
        }
        self.undo.push(before);
        if self.undo.len() > SNAPSHOTS {
            self.undo.remove(0);
        }
        self.redo.clear();
        Ok(())
    }

    fn save_as(&mut self, target: &Path) -> Result<(), String> {
        if target == self.path {
            return Err("Choose a different file name to keep the original unchanged.".into());
        }
        let pdf = self.pdf()?;
        let text = target
            .to_str()
            .ok_or_else(|| "The file name is not valid text.".to_string())?;
        pdf.save(text).map_err(|e| e.to_string())
    }

    fn save(&mut self) -> Result<(), String> {
        let err = |e: mupdf::Error| e.to_string();
        let pdf = self.pdf()?;
        let target = self
            .path
            .to_str()
            .ok_or_else(|| "The file name is not valid text.".to_string())?;
        if pdf.can_be_saved_incrementally() {
            let mut o = PdfWriteOptions::default();
            o.set_incremental(true);
            return pdf.save_with_options(target, o).map_err(err);
        }
        let tmp = format!("{target}{SAVE_SUFFIX}");
        pdf.save(&tmp).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }
}
