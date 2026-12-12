//! Search inside the text files of a folder, for File Explorer.
use super::{Kind, Locked, MAX_TEXT, Result, WorkspaceFiles, parts, sealing};
use anyhow::ensure;
use serde::Serialize;

const MAX_FILES: usize = 2000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_HITS: usize = 200;
const HITS_PER_FILE: usize = 5;
const SNIPPET: usize = 160;

#[derive(Debug, Serialize)]
pub(in crate::portal) struct Hit {
    pub path: String,
    /// 1 based line number.
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Default, Serialize)]
pub(in crate::portal) struct Found {
    pub hits: Vec<Hit>,
    pub files: usize,
    pub truncated: bool,
    /// Encrypted notes this server's key cannot open.
    pub locked: usize,
}

/// A short piece of `line` around byte `at`, cut on character boundaries.
fn snippet(line: &str, at: usize) -> String {
    let line = line.trim_end();
    if line.len() <= SNIPPET {
        return line.trim_start().to_owned();
    }
    let mut start = at.saturating_sub(SNIPPET / 3);
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + SNIPPET).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    out.push_str(line[start..end].trim());
    if end < line.len() {
        out.push_str("...");
    }
    out
}

impl WorkspaceFiles {
    /// Finds lines containing `query`, ignoring case, in text files and
    /// readable encrypted notes under a folder.
    pub fn find_text(&self, relative_dir: &str, query: &str) -> Result<Found> {
        let query = query.trim();
        let count = query.chars().count();
        ensure!(
            (2..=200).contains(&count),
            "Search for 2 to 200 characters."
        );
        self.directory(&parts(relative_dir)?)?;
        let needle = query.to_lowercase();
        let mut candidates = Vec::new();
        let walked = self.walk(relative_dir, |path, entry| {
            let readable = entry.kind == Kind::File
                && (entry.previewable
                    || (entry.sealed
                        && entry.size.unwrap_or(u64::MAX)
                            <= (MAX_TEXT + sealing::OVERHEAD) as u64));
            if readable {
                candidates.push(path.to_owned());
            }
            candidates.len() <= MAX_FILES
        })?;
        let mut out = Found {
            truncated: walked,
            ..Found::default()
        };
        let mut bytes = 0usize;
        for path in candidates {
            if out.files >= MAX_FILES || bytes >= MAX_BYTES || out.hits.len() >= MAX_HITS {
                out.truncated = true;
                break;
            }
            let doc = match self.preview(&path) {
                Ok(doc) => doc,
                Err(error) if error.is::<Locked>() => {
                    out.locked += 1;
                    continue;
                }
                Err(_) => continue,
            };
            out.files += 1;
            bytes += doc.text.len();
            let mut in_file = 0;
            for (index, line) in doc.text.lines().enumerate() {
                let lower = line.to_lowercase();
                let Some(at) = lower.find(&needle) else {
                    continue;
                };
                // Lowercasing can change byte lengths; fall back to the line start.
                let at = if lower.len() == line.len() { at } else { 0 };
                out.hits.push(Hit {
                    path: path.clone(),
                    line: index + 1,
                    text: snippet(line, at),
                });
                in_file += 1;
                if in_file >= HITS_PER_FILE || out.hits.len() >= MAX_HITS {
                    break;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn snippets_stay_short_and_on_character_boundaries() {
        let line = format!("{}needle{}", "é".repeat(200), "ü".repeat(200));
        let at = line.find("needle").unwrap();
        let cut = super::snippet(&line, at);
        assert!(cut.contains("needle"));
        assert!(cut.starts_with("...") && cut.ends_with("..."));
        assert!(cut.len() <= super::SNIPPET + 6);
    }
}
