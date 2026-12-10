use std::collections::BTreeSet;

use super::recipe::WordList;

const BUILTIN: &str = include_str!("../../data/eff_large_wordlist.txt");
const FILE_LIMIT: u64 = 8 << 20;
const MIN_WORDS: usize = 1024;
const MAX_WORD_CHARS: usize = 32;

fn usable(w: &str) -> bool {
    !w.is_empty() && w.chars().count() <= MAX_WORD_CHARS && !w.contains(char::is_whitespace)
}

pub fn load(list: &WordList) -> Result<Vec<String>, String> {
    match list {
        WordList::Builtin => Ok(BUILTIN
            .lines()
            .map(str::trim)
            .filter(|w| usable(w))
            .map(str::to_string)
            .collect()),
        WordList::File(path) => {
            let text = rot_sys::fsutil::read_capped(path, FILE_LIMIT)
                .map_err(|e| format!("Cannot read the word list {}: {e:#}", path.display()))?;
            let unique: BTreeSet<&str> =
                text.lines().map(str::trim).filter(|w| usable(w)).collect();
            if unique.len() < MIN_WORDS {
                return Err(format!(
                    "The word list {} has {} usable words; at least {MIN_WORDS} are needed.",
                    path.display(),
                    unique.len()
                ));
            }
            Ok(unique.into_iter().map(str::to_string).collect())
        }
    }
}
