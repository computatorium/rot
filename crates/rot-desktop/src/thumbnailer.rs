use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rot_sys::process::Cmd;

use crate::mime::MimeDb;
use crate::thumbs::Size;

const TIMEOUT: Duration = Duration::from_secs(20);
const PNG_MAX: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnailer {
    pub exec: Vec<String>,
    pub mimes: Vec<String>,
}

pub fn parse(text: &str) -> Option<Thumbnailer> {
    let mut in_entry = false;
    let (mut exec, mut mimes) = (None, Vec::new());
    for line in text.lines() {
        let t = line.trim();
        if let Some(g) = t.strip_prefix('[').and_then(|g| g.strip_suffix(']')) {
            in_entry = g == "Thumbnailer Entry";
        } else if in_entry && let Some((k, v)) = t.split_once('=') {
            match k.trim() {
                "Exec" => exec = crate::entry::split_exec(v.trim()),
                "MimeType" => {
                    mimes = v
                        .split(';')
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                _ => {}
            }
        }
    }
    let exec = exec.filter(|e| !e.is_empty())?;
    (!mimes.is_empty()).then_some(Thumbnailer { exec, mimes })
}

pub fn load(dirs: &[PathBuf]) -> Vec<Thumbnailer> {
    let mut seen: Vec<std::ffi::OsString> = Vec::new();
    let mut out = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d.join("thumbnailers")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "thumbnailer"))
            .collect();
        files.sort();
        for f in files {
            let Some(name) = f.file_name().map(std::ffi::OsStr::to_os_string) else {
                continue;
            };
            if seen.contains(&name) {
                continue;
            }
            seen.push(name);
            if let Ok(Some(text)) = rot_sys::fsutil::read_opt(&f)
                && let Some(t) = parse(&text)
            {
                out.push(t);
            }
        }
    }
    out
}

fn system() -> &'static (Vec<Thumbnailer>, MimeDb) {
    static ALL: OnceLock<(Vec<Thumbnailer>, MimeDb)> = OnceLock::new();
    ALL.get_or_init(|| (load(&crate::entry::data_dirs()), MimeDb::load_system()))
}

pub fn expand(exec: &[String], input: &Path, output: &Path, size: u32) -> Vec<String> {
    let uri = crate::file_uri(input);
    exec.iter()
        .map(|a| {
            let mut out = String::new();
            let mut it = a.chars();
            while let Some(c) = it.next() {
                if c != '%' {
                    out.push(c);
                    continue;
                }
                match it.next() {
                    Some('i') => out.push_str(&input.to_string_lossy()),
                    Some('o') => out.push_str(&output.to_string_lossy()),
                    Some('u') => out.push_str(&uri),
                    Some('s') => out.push_str(&size.to_string()),
                    Some('%') => out.push('%'),
                    Some(o) => {
                        out.push('%');
                        out.push(o);
                    }
                    None => out.push('%'),
                }
            }
            out
        })
        .collect()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn generate(path: &Path, size: Size) -> Option<rot_codec::Frame> {
    let (all, db) = system();
    let mime = db.type_of_path(path, false);
    let canon = db.canonical(&mime).to_string();
    let t = all
        .iter()
        .find(|t| t.mimes.iter().any(|m| **m == *mime || *m == canon))?;
    let root = crate::thumbs::root()?;
    std::fs::create_dir_all(&root).ok()?;
    let tmp = root.join(format!(
        "tmp-{}-{}.png",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let argv = expand(&t.exec, path, &tmp, size.px());
    let (program, args) = argv.split_first()?;
    let cmd = Cmd::path(rot_sys::tools::find(program)?).args(args);
    let deadline = Instant::now() + TIMEOUT;
    let ran = cmd.capture_until(&|| Instant::now() >= deadline);
    let frame = ran
        .ok()
        .filter(rot_sys::process::Finished::success)
        .and_then(|_| rot_codec::decode_path(&tmp, PNG_MAX).ok())
        .and_then(|mut d| d.frames.pop());
    let _ = std::fs::remove_file(&tmp);
    frame
}
