use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept(Vec<PathBuf>),

    Enter(PathBuf),

    Confirm(PathBuf, String),

    Refuse(String),
}

impl FileLogic {
    pub(super) fn decide(&self, picked: &[(String, bool)], name: &str) -> Verdict {
        let (cwd, home, names) = (self.cwd.as_path(), self.home.as_path(), &self.names);
        let confirmed = self.confirm.as_deref();
        let default_ext = self.filter().and_then(Filter::default_extension);
        match self.mode {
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
            Mode::Folder { multiple: false } => match picked {
                [(n, true)] => Verdict::Accept(vec![cwd.join(n)]),
                _ => Verdict::Accept(vec![cwd.to_path_buf()]),
            },
            Mode::Folder { multiple: true } => {
                let dirs: Vec<PathBuf> = picked
                    .iter()
                    .filter(|(_, d)| *d)
                    .map(|(n, _)| cwd.join(n))
                    .collect();
                if dirs.is_empty() {
                    Verdict::Accept(vec![cwd.to_path_buf()])
                } else {
                    Verdict::Accept(dirs)
                }
            }
            Mode::SaveInto => {
                let dir = match picked {
                    [(n, true)] => cwd.join(n),
                    _ => cwd.to_path_buf(),
                };
                let paths: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
                let taken: Vec<&str> = names
                    .iter()
                    .zip(&paths)
                    .filter(|(_, p)| p.exists())
                    .map(|(n, _)| n.as_str())
                    .collect();
                if taken.is_empty() || confirmed == Some(dir.as_path()) {
                    return Verdict::Accept(paths);
                }
                let why = match taken.as_slice() {
                    [one] => format!("{one} already exists. Press Replace to overwrite it."),
                    many => format!(
                        "{} files already exist in {}. Press Replace to overwrite them.",
                        many.len(),
                        dir.display()
                    ),
                };
                Verdict::Confirm(dir, why)
            }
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
                    let why = format!(
                        "{} already exists. Press Replace to overwrite it.",
                        p.file_name()
                            .map_or(String::new(), |n| n.to_string_lossy().into_owned())
                    );
                    return Verdict::Confirm(p, why);
                }
                Verdict::Accept(vec![p])
            }
        }
    }
}
