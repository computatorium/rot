use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rot_sys::cancel::CancelToken;
use rot_sys::fsutil::xdg_cache_home;
use rot_sys::process::Cmd;

#[derive(Clone, Copy)]
enum Kind {
    PostScript,
    EncapsulatedPostScript,
    DjVu,
}

fn kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ps" => Some(Kind::PostScript),
        "eps" => Some(Kind::EncapsulatedPostScript),
        "djvu" | "djv" => Some(Kind::DjVu),
        _ => None,
    }
}

pub fn needs_conversion(path: &Path) -> bool {
    kind(path).is_some()
}

fn cache_name(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    mtime.hash(&mut h);
    meta.len().hash(&mut h);
    let dir = xdg_cache_home()
        .map_err(|e| e.to_string())?
        .join("rot/reader/converted");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(format!("{:016x}.pdf", h.finish())))
}

pub fn to_pdf(path: &Path) -> Result<PathBuf, String> {
    let Some(kind) = kind(path) else {
        return Ok(path.to_path_buf());
    };
    let out = cache_name(path)?;
    if out.is_file() {
        return Ok(out);
    }
    let part = out.with_extension("part");
    let cmd = match kind {
        Kind::DjVu => Cmd::tool("ddjvu")
            .map_err(|_| "DjVu needs djvulibre (ddjvu) to be installed.".to_string())?
            .arg("-format=pdf")
            .arg(path)
            .arg(&part),
        Kind::PostScript | Kind::EncapsulatedPostScript => {
            let mut c = Cmd::tool("gs")
                .map_err(|_| "PostScript needs Ghostscript (gs) to be installed.".to_string())?
                .args([
                    "-q",
                    "-dNOPAUSE",
                    "-dBATCH",
                    "-dSAFER",
                    "-sDEVICE=pdfwrite",
                ]);
            if matches!(kind, Kind::EncapsulatedPostScript) {
                c = c.arg("-dEPSCrop");
            }
            let mut target = std::ffi::OsString::from("-sOutputFile=");
            target.push(&part);
            c.arg(target).arg(path)
        }
    };
    let done = cmd
        .capture(&CancelToken::new())
        .map_err(|e| e.to_string())?;
    if !done.success() {
        let _ = std::fs::remove_file(&part);
        return Err(done.describe_failure("The converter"));
    }
    std::fs::rename(&part, &out).map_err(|e| e.to_string())?;
    Ok(out)
}
