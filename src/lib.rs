#![forbid(unsafe_code)]
//! Read selected legacy Inno Setup layouts without interpreting installer code.
//! See the README for supported profiles, hard limits and extraction policy.

mod format;
mod source;

use md5::{Digest, Md5};
use sha1::Sha1;
use source::Source;
use std::collections::HashSet;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAX_INPUT: u64 = 2 << 30;
const MAX_TOTAL: u64 = 4 << 30;
const MAX_FILE: u64 = 512 << 20;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn check(valid: bool, message: &'static str) -> io::Result<()> {
    if valid {
        Ok(())
    } else {
        Err(invalid(message))
    }
}

// Callers first isolate and length-check the fixed-size record containing the field.
fn le32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn read_at(file: &mut File, pos: u64, size: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0; size];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

#[derive(Debug)]
pub struct Entry {
    /// Zero-based location in the solid stream.
    pub index: usize,
    pub size: u64,
    /// Normalized path under app/ or tmp/.
    pub path: PathBuf,
    /// Additional nonempty file fields, for inspection only.
    pub fields: Vec<(usize, String)>,
    /// Relative destination. None for files outside the data policy.
    pub output: Option<PathBuf>,
    digest: Vec<u8>,
}

pub struct Package {
    source: Source,
    version: &'static str,
    entries: Vec<Entry>,
    start: u64,
    packed: u64,
}

impl Package {
    /// Open a raw installer or a specifically named installer in a ZIP.
    pub fn open(path: impl AsRef<Path>, member: Option<&str>) -> io::Result<Self> {
        format::parse(Source::open(File::open(path)?, member)?)
    }

    pub fn version(&self) -> &'static str {
        self.version
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Extract allowlisted files into a new directory under a trusted parent.
    /// Budget covers written files. The entire solid stream must still be decoded.
    pub fn extract(&mut self, destination: impl AsRef<Path>, budget: u64) -> io::Result<u64> {
        self.extract_with_progress(destination, budget, |_, _| Ok(()))
    }

    /// Report bytes written and total output bytes while decoding. Returning
    /// an error cancels the operation and removes the incomplete output tree.
    pub fn extract_with_progress(
        &mut self,
        destination: impl AsRef<Path>,
        budget: u64,
        mut progress: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        let total: u64 = self
            .entries
            .iter()
            .filter(|e| e.output.is_some())
            .map(|e| e.size)
            .sum();
        check(total <= budget, "output exceeds requested budget")?;
        progress(0, total)?;
        let root = destination.as_ref();
        self.source.verify_container()?;
        let input = self.source.range(self.start, self.packed)?;
        let mut reader = format::decoder(BufReader::new(input), self.version == "5.5.7")?;
        let mut dirs = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(root)?;
        let result = write_files(root, &self.entries, &mut reader, |done| {
            progress(done, total)
        });
        if let Err(error) = result {
            // Only remove the new private directory we successfully created.
            let _ = fs::remove_dir_all(root);
            return Err(error);
        }
        Ok(total)
    }
}

fn write_files(
    root: &Path,
    entries: &[Entry],
    stream: &mut impl Read,
    mut progress: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<()> {
    let mut written = 0;
    let mut created = HashSet::new();
    let mut buffer = [0; 65536];
    for entry in entries {
        let mut file = if let Some(path) = &entry.output {
            let mut dir = root.to_owned();
            for component in path.parent().unwrap().components() {
                dir.push(component);
                if created.insert(dir.clone()) {
                    fs::create_dir(&dir)?;
                }
            }
            Some(
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(root.join(path))?,
            )
        } else {
            None
        };
        let mut md5 = Md5::new();
        let mut sha1 = Sha1::new();
        let mut remaining = entry.size;
        while remaining > 0 {
            let n = remaining.min(buffer.len() as u64) as usize;
            let bytes = &mut buffer[..n];
            stream.read_exact(bytes)?;
            if let Some(out) = &mut file {
                if entry.digest.len() == 16 {
                    md5.update(&*bytes);
                } else {
                    sha1.update(&*bytes);
                }
                out.write_all(bytes)?;
                written += n as u64;
            }
            progress(written)?;
            remaining -= n as u64;
        }
        if let Some(mut out) = file {
            out.flush()?;
            let hash = if entry.digest.len() == 16 {
                md5.finalize().to_vec()
            } else {
                sha1.finalize().to_vec()
            };
            if hash != entry.digest {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("checksum mismatch for entry {}", entry.index),
                ));
            }
        }
    }
    check(stream.read(&mut [0])? == 0, "excess decoded payload")
}

#[cfg(test)]
mod tests;
