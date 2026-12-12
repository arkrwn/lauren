//! A folder downloaded as one zip archive. Files are stored without
//! compression, so the archive opens anywhere and costs no extra work here.
use super::{Kind, MAX_FILE, Result, WorkspaceFiles, parts};
use anyhow::ensure;
use serde::Serialize;

/// Most files in one archive.
const MAX_ENTRIES: usize = 2000;

#[derive(Debug, Serialize)]
pub(in crate::portal) struct Archive {
    /// File name to save the archive as.
    pub name: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub files: usize,
    /// Encrypted notes left out; they only open in Notes.
    pub sealed: usize,
    /// Files left out because the archive reached its size or count limit.
    pub skipped: usize,
}

fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (n, slot) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        table
    });
    !bytes.iter().fold(!0u32, |c, &b| {
        table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// Builds a stored (method 0) zip with UTF-8 names.
pub(super) fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    ensure!(
        files.len() <= u16::MAX as usize,
        "Too many files for one archive."
    );
    let mut out = Vec::new();
    let mut central = Vec::new();
    // 1980-01-01 00:00, the earliest DOS date, so archives do not depend on the clock.
    let (time, date) = (0u16, 0x0021u16);
    for (name, data) in files {
        let offset = u32::try_from(out.len())?;
        let crc = crc32(data);
        let size = u32::try_from(data.len())?;
        let name_len = u16::try_from(name.len())?;
        let mut header = Vec::with_capacity(30);
        header.extend(0x0403_4b50u32.to_le_bytes());
        header.extend(20u16.to_le_bytes());
        header.extend(0x0800u16.to_le_bytes());
        header.extend(0u16.to_le_bytes());
        header.extend(time.to_le_bytes());
        header.extend(date.to_le_bytes());
        header.extend(crc.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(name_len.to_le_bytes());
        header.extend(0u16.to_le_bytes());
        out.extend(&header);
        out.extend(name.as_bytes());
        out.extend(data);

        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(0x0314u16.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(0x0800u16.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend(time.to_le_bytes());
        central.extend(date.to_le_bytes());
        central.extend(crc.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend(size.to_le_bytes());
        central.extend(name_len.to_le_bytes());
        central.extend([0u8; 8]);
        central.extend((0o100_644u32 << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let central_offset = u32::try_from(out.len())?;
    let central_size = u32::try_from(central.len())?;
    let count = files.len() as u16;
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(central_size.to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

impl WorkspaceFiles {
    /// Packs the files under a folder, up to [`MAX_FILE`] in all. Encrypted
    /// notes are left out, as a single download leaves them out.
    pub fn zip_folder(&self, relative_dir: &str) -> Result<Archive> {
        let path = parts(relative_dir)?;
        self.directory(&path)?;
        let base = path.last().copied().unwrap_or("workspace");
        let mut found = Vec::new();
        let (mut sealed, mut skipped) = (0usize, 0usize);
        let cut = self.walk(relative_dir, |path, entry| {
            if entry.kind != Kind::File {
                return true;
            }
            if entry.sealed {
                sealed += 1;
            } else if entry.downloadable {
                found.push((path.to_owned(), entry.size.unwrap_or_default()));
            } else {
                skipped += 1;
            }
            true
        })?;
        let mut files = Vec::new();
        let mut total = 0u64;
        for (path, size) in found {
            if files.len() >= MAX_ENTRIES || total + size > MAX_FILE as u64 {
                skipped += 1;
                continue;
            }
            let Ok(file) = self.download(&path) else {
                skipped += 1;
                continue;
            };
            total += file.bytes.len() as u64;
            let inner = if relative_dir.is_empty() {
                path.as_str()
            } else {
                &path[relative_dir.len() + 1..]
            };
            files.push((format!("{base}/{inner}"), file.bytes));
        }
        ensure!(
            !files.is_empty(),
            "This folder has no files that can be downloaded."
        );
        Ok(Archive {
            name: format!("{base}.zip"),
            bytes: zip(&files)?,
            files: files.len(),
            sealed,
            skipped: skipped + usize::from(cut),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(super::crc32(b"123456789"), 0xCBF4_3926);
    }
}
