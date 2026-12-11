use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept(Vec<PathBuf>),

    Enter(PathBuf),

    Confirm(PathBuf),

    Refuse(String),
}

pub(crate) fn decide(
    mode: Mode,
    cwd: &Path,
    picked: &[(String, bool)],
    name: &str,
    confirmed: Option<&Path>,
    default_ext: Option<&str>,
    home: &Path,
) -> Verdict {
    match mode {
        Mode::Open { .. } => match picked {
            [] => Verdict::Refuse("Choose a file".into()),
            [(n, true)] => Verdict::Enter(cwd.join(n)),
            many => {
                let files: Vec<PathBuf> = many
                    .iter()
                    .filter(|(_, d)| !*d)
                    .map(|(n, _)| cwd.join(n))
                    .collect();
                if files.is_empty() {
                    Verdict::Refuse("Choose a file".into())
                } else {
                    Verdict::Accept(files)
                }
            }
        },
        Mode::Folder => match picked {
            [(n, true)] => Verdict::Accept(vec![cwd.join(n)]),
            _ => Verdict::Accept(vec![cwd.to_path_buf()]),
        },
        Mode::Save => {
            let name = name.trim();
            if name.is_empty() {
                return Verdict::Refuse("Type a file name".into());
            }
            let mut p = resolve(name, cwd, home);
            if p.is_dir() {
                return Verdict::Enter(p);
            }
            let Some(file) = p.file_name().map(|f| f.to_string_lossy().into_owned()) else {
                return Verdict::Refuse("Type a file name".into());
            };
            if let Some(ext) = default_ext
                && !file.contains('.')
            {
                p.set_file_name(format!("{file}.{ext}"));
            }
            if !p.parent().is_some_and(Path::is_dir) {
                return Verdict::Refuse(format!(
                    "The folder {} does not exist",
                    p.parent()
                        .map_or(String::new(), |d| d.display().to_string())
                ));
            }
            if p.exists() && confirmed != Some(p.as_path()) {
                return Verdict::Confirm(p);
            }
            Verdict::Accept(vec![p])
        }
    }
}
