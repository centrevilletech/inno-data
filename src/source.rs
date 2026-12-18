//! Narrow ZIP transport. Member names are never passed to the filesystem.
use crate::{check, invalid, le32, read_at, MAX_INPUT};
use flate2::read::DeflateDecoder;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

pub(crate) trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}

pub(crate) struct Source {
    stream: Box<dyn Input>,
    base: u64,
    pub len: u64,
    crc: Option<u32>,
}

impl Source {
    pub fn open(mut file: File, member: Option<&str>) -> io::Result<Self> {
        let len = file.metadata()?.len();
        check(len <= MAX_INPUT, "input exceeds limit")?;
        let Some(name) = member else {
            return Ok(Self {
                stream: Box::new(file),
                base: 0,
                len,
                crc: None,
            });
        };
        // Only single-disk ZIP32 with no archive comment or data descriptors.
        check(len >= 22, "short ZIP")?;
        let tail = read_at(&mut file, len - 22, 22)?;
        check(
            &tail[..8] == b"PK\x05\x06\0\0\0\0" && tail[20..] == [0; 2],
            "unsupported ZIP",
        )?;
        let count = le16(&tail, 10);
        let start = u64::from(le32(&tail, 16));
        let size = le32(&tail, 12) as usize;
        check(
            count == le16(&tail, 8)
                && count <= 1024
                && size <= 1024 * 1024
                && start + size as u64 == len - 22,
            "invalid ZIP directory",
        )?;
        let bytes = read_at(&mut file, start, size)?;
        let mut dir = &bytes[..];
        let mut selected = None;
        for _ in 0..count {
            check(
                dir.len() >= 46 && dir.starts_with(b"PK\x01\x02"),
                "short ZIP entry",
            )?;
            let n = le16(dir, 28);
            let end = 46 + n + le16(dir, 30) + le16(dir, 32);
            check(end <= dir.len(), "invalid ZIP entry size")?;
            if &dir[46..46 + n] == name.as_bytes() {
                check(selected.is_none(), "ambiguous ZIP member")?;
                selected = Some(&dir[..46]);
            }
            dir = &dir[end..];
        }
        check(dir.is_empty(), "unexpected ZIP directory data")?;
        let entry = selected.ok_or_else(|| invalid("ZIP member not found"))?;
        check(
            le16(entry, 8) & !0x800 == 0 && le16(entry, 34) == 0,
            "unsupported ZIP flags",
        )?;
        let method = le16(entry, 10);
        let crc = le32(entry, 16);
        let packed = u64::from(le32(entry, 20));
        let len = u64::from(le32(entry, 24));
        let pos = u64::from(le32(entry, 42));
        let local = read_at(&mut file, pos, 30 + name.len())?;
        check(
            local.starts_with(b"PK\x03\x04")
                && local[6..26] == entry[8..28]
                && le16(&local, 26) == name.len()
                && &local[30..] == name.as_bytes(),
            "ZIP local header mismatch",
        )?;
        let base = pos + local.len() as u64 + le16(&local, 28) as u64;
        check(
            base + packed <= start && len <= MAX_INPUT,
            "invalid ZIP member range",
        )?;
        match method {
            0 if len == packed => Ok(Self {
                stream: Box::new(file),
                base,
                len,
                crc: Some(crc),
            }),
            8 if len <= 32 << 20 && packed <= 32 << 20 => {
                file.seek(SeekFrom::Start(base))?;
                let mut bytes = Vec::with_capacity(len as usize + 1);
                let mut decoder = DeflateDecoder::new(file.take(packed));
                decoder.by_ref().take(len + 1).read_to_end(&mut bytes)?;
                check(
                    bytes.len() as u64 == len
                        && decoder.total_in() == packed
                        && crc32fast::hash(&bytes) == crc,
                    "bad deflated ZIP member",
                )?;
                Ok(Self {
                    stream: Box::new(Cursor::new(bytes)),
                    base: 0,
                    len,
                    crc: None,
                })
            }
            _ => Err(invalid("unsupported ZIP compression or member size")),
        }
    }

    pub fn range(
        &mut self,
        start: u64,
        size: u64,
    ) -> io::Result<io::Take<&mut (dyn Input + 'static)>> {
        check(
            start <= self.len && size <= self.len - start,
            "range outside installer",
        )?;
        self.stream.seek(SeekFrom::Start(self.base + start))?;
        Ok((&mut *self.stream).take(size))
    }

    pub fn bytes(&mut self, start: u64, size: usize) -> io::Result<Vec<u8>> {
        let mut buf = vec![0; size];
        self.range(start, size as u64)?.read_exact(&mut buf)?;
        Ok(buf)
    }

    pub fn verify_container(&mut self) -> io::Result<()> {
        if let Some(expected) = self.crc {
            let len = self.len;
            let mut input = self.range(0, len)?;
            let mut crc = crc32fast::Hasher::new();
            let mut buf = [0; 65536];
            while input.limit() > 0 {
                let n = input.read(&mut buf)?;
                check(n > 0, "short ZIP member")?;
                crc.update(&buf[..n]);
            }
            check(crc.finalize() == expected, "stored ZIP member CRC mismatch")?;
        }
        Ok(())
    }
}

fn le16(data: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([data[offset], data[offset + 1]]) as usize
}
