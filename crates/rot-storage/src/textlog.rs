use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result};

pub fn event_line(v: &serde_json::Value) -> Option<String> {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Some(match v["event"].as_str()? {
        "phase" => format!("== {} ({} steps)", s("phase"), v["steps"]),
        "step-start" => format!("[{} {}] {}", s("phase"), v["index"], s("label")),
        "output" => format!("    {}", s("line")),
        "step-failed" => format!(
            "FAILED: {}\n  {}\n  Recovery: {}",
            s("label"),
            s("detail"),
            s("recovery")
        ),
        "refused" => format!("REFUSED: {}", s("reason")),
        _ => return None,
    })
}

pub struct TextLog {
    file: Option<File>,
    buf: Vec<u8>,
}

impl TextLog {
    pub fn open(path: Option<&Path>) -> Result<TextLog> {
        let file = match path {
            Some(p) => {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)
                        .with_context(|| format!("creating {}", d.display()))?;
                }
                Some(
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .mode(0o600)
                        .open(p)
                        .with_context(|| format!("opening {}", p.display()))?,
                )
            }
            None => None,
        };
        Ok(TextLog {
            file,
            buf: Vec::new(),
        })
    }
}

impl Write for TextLog {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.file {
            f.write_all(b)?;
        }
        self.buf.extend_from_slice(b);
        while let Some(n) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=n).collect();
            if let Some(text) = serde_json::from_slice::<serde_json::Value>(&line)
                .ok()
                .as_ref()
                .and_then(event_line)
            {
                eprintln!("{text}");
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), File::flush)
    }
}
